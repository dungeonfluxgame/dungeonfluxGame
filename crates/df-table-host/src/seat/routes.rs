//! The seat routes: the phone's (`df_playground::path::PLAY_*`, on the player listener and the
//! loopback listener) and the dev routes that manage the players books (`path`, loopback only).
//!
//! Every player route reads the seat key from its header and takes the seat from the book, never
//! from the body; every answer is a `SeatReply`. Each step writes one `SEAT` line with the seat,
//! the kind or the reason, never the key or its hash and never a name.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{ConnectInfo, State};
use axum::http::header::RETRY_AFTER;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Router};
use serde::Deserialize;
use tokio::task::JoinHandle;

use df_playground::clues::ClueNote;
use df_playground::home::change::HomeEdit;
use df_playground::limits::{
    MAXIMUM_CAPTION_CHARACTERS, MAXIMUM_CLUE_NOTES, MAXIMUM_CLUE_PICTURES, MAXIMUM_NAME_CHARACTERS,
};
use df_playground::look::wire::PackStatus;
use df_playground::overlay::Edit;
use df_playground::pages::wire::{BuyDone, PagesErrorKind};
use df_playground::path::{
    PLAY_HELLO, PLAY_HERO_ACCOUNT, PLAY_HERO_CHRONICLE, PLAY_HERO_DELETE, PLAY_HERO_EXPORT,
    PLAY_HERO_IMPORT, PLAY_HERO_RENAME, PLAY_HEROES, PLAY_JOIN, PLAY_JOIN_CODE, PLAY_JOIN_STATUS,
    PLAY_ROOM, PLAY_SEAT_ACTION, PLAY_SEAT_HOST, PLAY_SEAT_HOST_BATTLE,
    PLAY_SEAT_HOST_BATTLE_FINISH, PLAY_SEAT_POOL, PLAY_SEAT_POOL_CONTRIBUTE, PLAY_SEAT_PRIVACY,
    PLAY_SEAT_TRANSCRIBE, PLAY_SEAT_VIEW,
};
use df_playground::scene::SceneChange;
use df_playground::seat::wire::{
    AnsweredBy, CastDone, ChronicleDecision, ClueCombineReply, ClueCombineRequest, ClueDeleteReply,
    ClueDeleteRequest, ClueIllustrateReply, ClueIllustrateRequest, ClueRestoreReply,
    ClueRestoreRequest, CodeCheck, CodeTaken, HelloReply, HeroAccountLinkRequest,
    HeroChronicleEntry, HeroDeleteRequest, HeroExportRequest, HeroImportRequest, HeroPassportReply,
    HeroRenameRequest, HeroesReply, HostChoice, HostClaimReply, HostClaimRequest, JoinRequest,
    JoinStatus, LobbyStep, PLAY_SEAT_CLUES_COMBINE, PLAY_SEAT_CLUES_DELETE,
    PLAY_SEAT_CLUES_ILLUSTRATE, PLAY_SEAT_CLUES_RESTORE, PLAY_SEAT_VISUAL_MODE,
    PoolContributeRequest, RoomPrivacyReply, RoomPrivacyRequest, RoomReply, RoomState, SayKind,
    SeatAction, SeatCard, SeatHeroAbility, SeatHeroProfile, SeatIntentReply, SeatOutcome,
    SeatStory, SeatStt, SeatView, SessionPoolSummary, SessionPoolView, StoryLine, TableHero,
    TablePlayer, TableStage, TvScreen, VisualModeReply, VisualModeRequest,
};
use df_rules::local_journey::valid_character_name;
use df_table::lobby::LobbyAction;
use df_table::ports::Clock;

use super::HostTake;
use super::book::{Book, Books, Holder, SeatRecord, VerifiedAccountId};
use super::key::{KeyHash, SeatCaller};
use super::live_state::{
    PersistedCluesState, attach_media_to_note, load_checkpoint, load_clues_state, save_checkpoint,
    save_clues_state,
};
use super::request::{SeatActionError, SeatError};
use super::room::Missed;
use super::scenario::{self, HeroLaunch, persona_of};
use super::table::{self, ActionResult};
use super::talk::{Begun, CastNote, Line};
use crate::blocking::{run_blocking, run_tracked};
use crate::dev_http::{RouteError, read_body, reply};
use crate::engine::request::AudienceSpec;
use crate::imagegen::{Aspect, ImageRequest, JobState, JobView, Purpose};
use crate::observe::WallClock;
use crate::state::AppState;
use crate::world::InventoryError;
use crate::world::book::WorldCommitError;
use crate::world::document::OperationKey;

#[cfg(feature = "dev-surfaces")]
mod dev;
#[cfg(feature = "dev-surfaces")]
pub(crate) use self::dev::dev_router;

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

/// The body of `PLAY_HELLO`: nothing but the key in its header.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HelloBody {}

/// Milliseconds since the Unix epoch now, from the host's wall clock. Read at the edge.
fn now_ms() -> u64 {
    WallClock.now_ms()
}

fn checked_name(name: &str) -> Result<&str, SeatError> {
    if valid_character_name(name) {
        Ok(name)
    } else {
        Err(SeatError::InvalidName)
    }
}

/// Writes `SEAT refused reason=<key>` for a refusal a phone was given, then answers.
fn answer_phone<T: serde::Serialize>(state: &AppState, result: Result<T, SeatError>) -> Response {
    if let Err(error) = &result {
        state.record_line(format!("SEAT refused reason={}", error.key()));
    }
    reply(result)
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
async fn room(State(state): State<Arc<AppState>>) -> Response {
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
async fn hello(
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
            state.record_line("SEAT hello known=no".to_owned());
            return Ok(HelloReply::Unknown { friends });
        };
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

/// Where a request came from, for counting a run of wrong room codes: the phone's address on the
/// player listener; the loopback listener says none. When behind a local reverse proxy (loopback
/// peer), respects the rightmost valid IP in `X-Forwarded-For` (falling back to `X-Real-Ip`) so
/// one mistyped room code does not lock out every player sharing the proxy. When peer address info
/// is absent, forwarded headers are untrusted and ignored.
fn caller_address(
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: &HeaderMap,
) -> String {
    let peer_ip = connection.map(|Extension(ConnectInfo(address))| address.ip());
    crate::guard::client_ip_for_peer(peer_ip, headers)
        .map_or_else(|| "loopback".to_owned(), |ip| ip.to_string())
}

/// Whether `code`, from `address`, is the room's (`room::RoomDoor::check`), answered at once: a
/// wrong one is `code_mismatch` and opens the address's wait; any try inside it is
/// `too_many_guesses`, unchecked. One `SEAT <step> refused reason=code_mismatch misses=
/// delay_ms=` or `SEAT <step> refused reason=too_many_guesses retry_after_ms=` line.
fn admit_code(state: &AppState, step: &str, address: &str, code: &str) -> Result<(), SeatError> {
    admit(
        state,
        step,
        state.seats().check_code(address, code),
        ("code_mismatch", SeatError::CodeMismatch),
    )
}

/// `checked` (a try at the room code or the host key) as the route answers it: a miss is `wrong`
/// (its line reason and its error), a try inside the address's wait is `too_many_guesses`.
fn admit(
    state: &AppState,
    step: &str,
    checked: Result<(), Missed>,
    wrong: (&str, SeatError),
) -> Result<(), SeatError> {
    match checked {
        Ok(()) => Ok(()),
        Err(Missed::Wrong { misses, delay }) => {
            state.record_line(format!(
                "SEAT {step} refused reason={} misses={misses} delay_ms={}",
                wrong.0,
                delay.as_millis()
            ));
            Err(wrong.1)
        }
        Err(Missed::TooSoon { retry_after }) => {
            let retry_after_ms = retry_after.as_millis();
            state.record_line(format!(
                "SEAT {step} refused reason=too_many_guesses retry_after_ms={retry_after_ms}"
            ));
            Err(SeatError::TooManyGuesses {
                retry_after_s: u64::try_from(retry_after_ms.div_ceil(1_000)).unwrap_or(u64::MAX),
            })
        }
    }
}

/// [`answer_phone`] for a route that checks the room code: `too_many_guesses` also carries
/// `Retry-After`.
fn answer_code_route<T: serde::Serialize>(
    state: &AppState,
    result: Result<T, SeatError>,
) -> Response {
    let retry_after_s = match &result {
        Err(SeatError::TooManyGuesses { retry_after_s }) => Some(*retry_after_s),
        _ => None,
    };
    let mut response = answer_phone(state, result);
    if let Some(seconds) = retry_after_s {
        response
            .headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from(seconds));
    }
    response
}

/// `POST PLAY_JOIN_CODE`: whether the room code typed at Next is the table's, checked as a join
/// checks it (`admit_code`), so the phone asks again before the player names themselves. One
/// `SEAT code taken` line when it is.
async fn join_code_check(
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
async fn join(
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
                        if !super::room::constant_time_eq(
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
async fn rejoin(state: &AppState, key: &KeyHash) -> Result<JoinStatus, SeatError> {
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
    super::presence::returned(state, record.seat);
    table::withheld_gate(state.engine()?, record.seat, joined).await?;
    Ok(JoinStatus::Seated {
        seat: open.books().card_of(&record),
    })
}

/// A guest named `name`: the key's own seat when it holds one, else the first free seat.
async fn seat_guest(state: &AppState, key: &KeyHash, name: &str) -> Result<JoinStatus, SeatError> {
    let mut open = state.seats().open().await?;
    let engine = state.engine()?;
    let held = open.books().seat_of(key).map(|record| record.seat);
    let seat = match held {
        Some(seat) => {
            table::sit_down(engine, seat).await?;
            seat
        }
        None => {
            let free = open.books().free_seats();
            let seat = table::take_free_seat(engine, &free).await?;
            state.seats().talk().forget_seat(seat);
            seat
        }
    };
    let card = open.books().seat(key, seat, Holder::Guest, name, now_ms());
    open.save(Book::Seats).await?;
    drop(open);
    #[cfg(feature = "dev-surfaces")]
    if state.seats().host_seat().is_none()
        && let Ok(HostTake::Claimed) = state.seats().claim_host(seat).await
    {
        state.record_line(format!(
            "SEAT host claimed seat={seat} source=dev_first_guest"
        ));
    }
    if state.playground().snapshot().controls.stt_on {
        state.seats().talk().set_stt(seat, true);
    }
    record_seated(state, &card);
    // Update the TV lobby immediately when a guest takes a seat, before they pick a hero.
    super::lobby::show(state).await;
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
fn is_host_grant_authorized(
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
    super::room::constant_time_eq(expected.as_bytes(), claimed.as_bytes())
}

/// Initial Shared Session Compute Authorization automatically transferred from a Host's seeded
/// account credit balance when opening a session whose pool starts at zero (`$2.00`).
const HOST_AUTO_OPEN_POOL_MICRO_USD: u64 = 2_000_000;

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
    let held = open.books().seat_of(key).map(|record| record.seat);
    let seat = match held {
        Some(seat) => {
            table::sit_down(engine, seat).await?;
            seat
        }
        None => {
            let free = open.books().free_seats();
            let seat = table::take_free_seat(engine, &free).await?;
            state.seats().talk().forget_seat(seat);
            seat
        }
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
        if role == df_campaign::account_grant::AccountRole::Host
            && state.spend().pool_balance_micro_usd() == 0
            && clamped > 0
        {
            let initial_cents = clamped.min(HOST_AUTO_OPEN_POOL_MICRO_USD)
                / df_commerce::margin::MICRO_USD_PER_CENT;
            if initial_cents > 0 {
                let op_id = format!("auto-open-host-{account_id}");
                match state
                    .spend()
                    .contribute_idempotent(&account_id, initial_cents, Some(&op_id))
                {
                    Ok(snapshot) => {
                        state.record_line_and_echo(format!(
                            "SEAT pool_auto_authorized seat={} payer={account_id} \
                             amount_cents={initial_cents} pool_balance_micro_usd={}",
                            card.seat, snapshot.pool_balance_micro_usd
                        ));
                    }
                    Err(error) => {
                        state.record_line(format!(
                            "SEAT pool_auto_authorize_skipped seat={} payer={account_id} \
                             reason={error:?}",
                            card.seat
                        ));
                    }
                }
            }
        }
    }
    let host_authorized =
        is_host_grant_authorized(role, token_table_id, expected_table_id(state).as_deref());
    if host_authorized && state.seats().host_seat().is_none() {
        let _ = state.seats().claim_host(card.seat).await;
    }
    let _ = state.seats().import_account_heroes(key).await;
    state.record_line(format!(
        "SEAT account_seated seat={} role={}",
        card.seat,
        if host_authorized { "host" } else { "player" }
    ));
    super::lobby::show(state).await;
    table::withheld_gate(engine, seat, true).await?;
    Ok(JoinStatus::Seated { seat: card })
}

fn record_seated(state: &AppState, card: &SeatCard) {
    state.record_line(format!(
        "SEAT seated seat={} kind={}",
        card.seat,
        card.kind.key()
    ));
}

/// `GET PLAY_JOIN_STATUS`.
async fn join_status(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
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

/// Enforces the engine's seat custody fence (`table::withheld_gate`) when an engine is running.
async fn check_seat_custody(state: &AppState, seat: u64) -> Result<(), SeatError> {
    if let Ok(engine) = state.engine() {
        table::withheld_gate(engine, seat, false).await?;
    }
    Ok(())
}

/// `GET PLAY_HEROES`.
async fn heroes(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let result = async {
        let key = KeyHash::from_headers(&headers)?;
        let _ = state.seats().import_account_heroes(&key).await;
        let mut open = state.seats().open().await?;
        let seat = open
            .books()
            .seat_of(&key)
            .ok_or(SeatError::UnknownKey)?
            .seat;
        let heroes = open.books().heroes_of(&key)?;
        drop(open);
        check_seat_custody(&state, seat).await?;
        Ok::<_, SeatError>(HeroesReply { heroes })
    }
    .await;
    reply(result)
}

/// Everyone the book seats, with whether the table has them now (a player who has not come back
/// since a restart is away) and whether they are ready, read from each seat's own view.
pub(crate) async fn table_players(
    state: &AppState,
    records: &[SeatRecord],
    own: Option<&KeyHash>,
) -> Result<Vec<TablePlayer>, SeatError> {
    let heroes = table_heroes(state, records).await?;
    table_players_with_heroes(state, records, heroes, own).await
}

async fn table_players_with_heroes(
    state: &AppState,
    records: &[SeatRecord],
    heroes: Vec<Option<TableHero>>,
    own: Option<&KeyHash>,
) -> Result<Vec<TablePlayer>, SeatError> {
    let engine = state.engine()?;
    // Batch per-seat authoritative engine queries concurrently instead of awaiting sequentially.
    let views = futures_util::future::try_join_all(
        records
            .iter()
            .map(|record| table::authoritative(engine, record.seat)),
    )
    .await?;
    let mut players = Vec::with_capacity(records.len());
    for ((record, hero), view) in records.iter().zip(heroes).zip(views) {
        // The roster is the table's own state: a seat that is held or revoked is still at the
        // table and ready or not, and only its own delivery is withheld.
        players.push(TablePlayer {
            seat: record.seat,
            name: record.name.clone(),
            present: table::is_seated(&view) && !state.seats().presence().has_left(record.seat),
            ready: table::is_ready(&view),
            you: own == Some(&record.key),
            hero,
        });
    }
    Ok(players)
}

fn heroes_from_books(books: &Books, records: &[SeatRecord]) -> Vec<Option<TableHero>> {
    records
        .iter()
        .map(|record| {
            let hero = books.hero(record.hero?)?;
            Some(TableHero {
                id: hero.id,
                name: hero.name.clone(),
                species: hero.species.clone(),
                class: hero.class.clone(),
                portrait: hero.portrait.clone(),
                pack: hero.pack.clone(),
            })
        })
        .collect()
}

/// Audience-safe facts read under the seat book lock to build each seated hero's public lobby
/// profile without exposing private account IDs, keys, or host notes.
struct HeroProfileSeed {
    seat: u64,
    hero_id: u64,
    name: String,
    species: String,
    class: String,
    portrait: Option<String>,
    backstory: df_playground::pages::creation::HeroBackstory,
    base_picks: BTreeMap<String, String>,
    carry_over_items: Vec<df_playground::seat::wire::CarriedItem>,
}

pub(crate) fn title_slug(id: &str) -> String {
    id.split(|ch: char| ch == '-' || ch == '_' || ch.is_whitespace())
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn trimmed_option(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn profile_seeds_from_books(books: &Books, records: &[SeatRecord]) -> Vec<HeroProfileSeed> {
    records
        .iter()
        .filter_map(|record| {
            let hero = books.hero(record.hero?)?;
            let portrait = hero
                .pack
                .ready
                .picture()
                .or_else(|| hero.pack.portrait.picture())
                .or(hero.portrait.as_deref())
                .or_else(|| hero.pack.headshot.picture())
                .map(str::to_owned);
            Some(HeroProfileSeed {
                seat: record.seat,
                hero_id: hero.id,
                name: hero.name.clone(),
                species: hero.species.clone(),
                class: hero.class.clone(),
                portrait,
                backstory: hero.backstory.clone(),
                base_picks: hero.base_picks.clone(),
                carry_over_items: hero.carry_over.items.clone(),
            })
        })
        .collect()
}

fn build_hero_profile(
    seed: HeroProfileSeed,
    sheet: Option<df_playground::pages::wire::HeroSheetView>,
) -> SeatHeroProfile {
    let mut equipment = sheet
        .as_ref()
        .map(|sheet| sheet.equipment.clone())
        .unwrap_or_default();
    for item in seed.carry_over_items {
        let label = if item.qty > 1 {
            format!("{} ×{}", item.name, item.qty)
        } else {
            item.name
        };
        if !equipment.iter().any(|existing| existing == &label) {
            equipment.push(label);
        }
    }
    let skills = sheet
        .as_ref()
        .map(|sheet| {
            sheet
                .skills
                .iter()
                .filter(|skill| skill.source.is_some() || skill.expertise)
                .map(|skill| {
                    let suffix = if skill.expertise { " (Expertise)" } else { "" };
                    format!("{} {:+}{suffix}", skill.name, skill.bonus)
                })
                .collect()
        })
        .unwrap_or_default();
    let ability_scores = sheet
        .as_ref()
        .map(|sheet| {
            sheet
                .abilities
                .iter()
                .map(|ability| SeatHeroAbility {
                    key: ability.key.to_uppercase(),
                    score: ability.score,
                    modifier: ability.modifier,
                })
                .collect()
        })
        .unwrap_or_default();
    SeatHeroProfile {
        seat: seed.seat,
        hero_id: seed.hero_id,
        name: seed.name,
        species: sheet
            .as_ref()
            .and_then(|sheet| trimmed_option(&sheet.species))
            .unwrap_or_else(|| title_slug(&seed.species)),
        class: sheet
            .as_ref()
            .and_then(|sheet| trimmed_option(&sheet.class))
            .unwrap_or_else(|| title_slug(&seed.class)),
        level: sheet.as_ref().map_or(1, |sheet| sheet.level),
        portrait: seed.portrait,
        max_hp: sheet.as_ref().map(|sheet| sheet.hit_points),
        armor_class: sheet.as_ref().map(|sheet| sheet.armor_class),
        armor_note: sheet
            .as_ref()
            .and_then(|sheet| trimmed_option(&sheet.armor_note)),
        initiative: sheet.as_ref().map(|sheet| sheet.initiative),
        speed_feet: sheet.as_ref().and_then(|sheet| sheet.speed_feet),
        ability_scores,
        background: sheet
            .as_ref()
            .and_then(|sheet| trimmed_option(&sheet.background)),
        origin_feats: sheet
            .as_ref()
            .map(|sheet| sheet.feats.clone())
            .unwrap_or_default(),
        outlook: sheet
            .as_ref()
            .and_then(|sheet| trimmed_option(&sheet.alignment)),
        skills,
        languages: sheet
            .as_ref()
            .map(|sheet| sheet.languages.clone())
            .unwrap_or_default(),
        equipment,
        backstory_summary: trimmed_option(&seed.backstory.quick),
        backstory_detail: trimmed_option(&seed.backstory.details),
    }
}

/// Builds audience-safe public hero profiles for every seated hero while the lobby gathers,
/// reading live creation sheets (`Reviewing` / `Ready`) and falling back to saved `base_picks`
/// for locked or imported heroes.
async fn party_profiles(state: &AppState, seeds: Vec<HeroProfileSeed>) -> Vec<SeatHeroProfile> {
    futures_util::future::join_all(seeds.into_iter().map(|seed| async move {
        let sheet = match crate::creation::hero_sheet(state, seed.seat).await {
            Ok(Some(sheet)) => Some(sheet),
            _ if !seed.base_picks.is_empty() => df_rules::hero::derive_hero(
                &format!("hero-{}", seed.hero_id),
                &seed.name,
                &seed.base_picks,
            )
            .ok()
            .map(|derived| crate::creation::sheet_view(&derived)),
            _ => None,
        };
        build_hero_profile(seed, sheet)
    }))
    .await
}

/// The hero each of `records` plays, from the hero library, with its pack.
async fn table_heroes(
    state: &AppState,
    records: &[SeatRecord],
) -> Result<Vec<Option<TableHero>>, SeatError> {
    let mut open = state.seats().open().await?;
    Ok(heroes_from_books(open.books(), records))
}

/// `GET PLAY_SEAT_VIEW`: the seat's view (one `ENGINE wire_view` line) as typed data, and who is
/// at the table.
async fn seat_view(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    reply(build_seat_view(&state, &headers).await)
}

/// Shared seat-view builder used by both `GET /play/seat/view` and `PlaygroundService.WatchSeat`.
pub(crate) async fn build_seat_view(
    state: &Arc<AppState>,
    headers: &HeaderMap,
) -> Result<SeatView, SeatError> {
    let SeatCaller { record } = SeatCaller::of(state, headers).await?;
    let (seat, holder) = (record.seat, record.key.clone());
    let built = async {
        let (key, persona) = (record.key, record.persona);
        // Who went away or came back shows on every phone's next look (`presence`).
        super::presence::sweep(state, now_ms()).await?;
        // The TV lobby follows the table while it gathers.
        super::lobby::show(state).await;
        // Read talk state before locking `SeatDesk::books` so all book reads batch into one lock.
        let ask = state.seats().talk().ask_of(seat).cloned();
        let asked_seat = state.seats().talk().single_asked_seat();
        let resolving_action = ask.is_none() && state.seats().talk().is_resolving(seat);
        let answered = state.seats().talk().answered_of(seat).cloned();
        let (records, heroes, profile_seeds, active_hero, answered_by) = {
            let mut open = state.seats().open().await?;
            let books = open.books();
            let records = books.records().to_vec();
            let heroes = heroes_from_books(books, &records);
            let profile_seeds = profile_seeds_from_books(books, &records);
            let active_hero = if ask.is_none() && !resolving_action {
                match asked_seat {
                    Some(other)
                        if other != seat
                            && books.record_at(other).is_some()
                            && !state.seats().presence().is_left(other) =>
                    {
                        Some(seat_hero_name(books, other))
                    }
                    _ => None,
                }
            } else {
                None
            };
            let answered_by = answered.map(|answered| AnsweredBy {
                ask: answered.ask,
                seat: answered.seat,
                hero: seat_hero_name(books, answered.seat),
                said: answered.said,
            });
            (records, heroes, profile_seeds, active_hero, answered_by)
        };
        let engine = state.engine()?;
        let (view, players) = tokio::try_join!(
            async {
                engine
                    .machine_view(AudienceSpec::Seat { seat })
                    .await
                    .map_err(SeatError::from)
            },
            table_players_with_heroes(state, &records, heroes, Some(&key)),
        )?;
        let gathering = table::is_gathering(&view);
        let party_profiles = if gathering {
            party_profiles(state, profile_seeds).await
        } else {
            Vec::new()
        };
        let mut host = state.seats().host_seat();
        if let Some(held) = host
            && !records.iter().any(|record| record.seat == held)
            && let Ok(mut open) = state.seats().open().await
        {
            if let Some(next_host) = state.seats().promote_fifo_host(open.books()) {
                let _ = open.save(Book::Seats).await;
                state.record_line(format!("SEAT host promoted seat={next_host} source=fifo"));
            }
            host = state.seats().host_seat();
        }
        let is_host = host == Some(seat);
        let host_name = host.and_then(|host| {
            records
                .iter()
                .find(|record| record.seat == host)
                .map(|record| record.name.clone())
        });
        // The play screen shows only once the table started; with a scenario, only while the
        // seat's day runs or after it ended (a binding left from an earlier host never shows).
        let playing = match state.seats().scenario() {
            Some(scenario) => scenario.playing(seat).await,
            None => persona,
        };
        let story = match playing.filter(|_| !table::is_gathering(&view)) {
            Some(persona) => Some(Box::new(story_of(state, seat, &persona).await)),
            None => None,
        };
        // Each read of the seat's talk is its own statement: the talk is locked while one runs.
        let talk_waiting = state.seats().talk().talk_waiting(seat);
        let notice = state.seats().talk().notice_of(seat);
        // The roll called for this seat's hero, and the card the shared screen showed for it:
        // the phone shows both as the screen does.
        let pending_roll = crate::persona::check::pending_roll(state, seat);
        if let Some(pending) = &pending_roll {
            state.seats().talk().roll_called(seat, &pending.roll_id);
        }
        let shown_roll = match state.playground().snapshot().scene.roll {
            Edit::Set(shown) => Some(shown.view),
            Edit::Keep | Edit::Clear => None,
        };
        let last_roll = state
            .seats()
            .talk()
            .last_roll(seat, shown_roll.as_ref())
            .map(Box::new);
        let stt = stt_of(state, seat);
        let (host_step, story_offers, story_state, story_draft) =
            super::adventure::view_of(state, is_host);
        Ok::<_, SeatError>(SeatView {
            revision: view
                .revision
                .as_ref()
                .and_then(|revision| revision.sequence)
                .unwrap_or_default(),
            stage: if table::is_gathering(&view) {
                TableStage::Gathering
            } else {
                TableStage::Playing
            },
            ready: table::is_ready(&view),
            can_toggle_ready: table::offers(&view, LobbyAction::Ready) || table::is_ready(&view),
            can_start: is_host
                && table::offers(&view, LobbyAction::Start)
                && !super::adventure::plotting(state)
                && super::adventure::story_stands(state),
            players,
            ask,
            active_hero,
            resolving_action,
            story,
            day_end: state
                .seats()
                .scenario()
                .and_then(|scenario| scenario.day_end(seat)),
            start_problem: state
                .seats()
                .scenario()
                .and_then(|scenario| scenario.start_problem(seat)),
            talk_waiting,
            stt,
            notice,
            pending_roll: pending_roll.map(Box::new),
            last_roll,
            answered_by,
            room_private: state.seats().room_private(),
            is_host,
            host_name,
            tv_screen: super::lobby::tv_screen_of(state, table::is_gathering(&view)),
            host_step,
            story_offers,
            story_state,
            story_draft,
            saved_adventures: if is_host {
                let dir = super::saves::saves_directory(state);
                let mut summaries = crate::blocking::run_blocking(
                    move || Ok::<_, ()>(super::saves::list_summaries(&dir)),
                    (),
                )
                .await
                .unwrap_or_default();
                if summaries.is_empty() && ensure_checkpoint_saved_for_continue(state).await {
                    let dir = super::saves::saves_directory(state);
                    summaries = crate::blocking::run_blocking(
                        move || Ok::<_, ()>(super::saves::list_summaries(&dir)),
                        (),
                    )
                    .await
                    .unwrap_or_default();
                }
                summaries
            } else {
                Vec::new()
            },
            active_battle: state.battle_session().battle_for_seat(seat),
            pending_chronicle: state
                .seats()
                .scenario()
                .and_then(|scenario| scenario.pending_chronicle(seat))
                .map(Box::new),
            session_pool: Some({
                let summary = state.spend().summary();
                SessionPoolSummary {
                    balance_micro_usd: summary.pool_balance_micro_usd,
                    total_contributed_micro_usd: summary.total_contributed_micro_usd,
                    total_billed_micro_usd: summary.total_billed_micro_usd,
                    profit_margin_bps: summary.profit_margin_bps,
                    enforced: summary.enforced,
                }
            }),
            party_profiles,
            visual_mode: state.narrative().visual_mode(),
        })
    }
    .await;
    gated(state, &holder, seat, built).await
}

/// `answer` for `holder`'s `seat`, given only if the seat is not withheld at this moment and the
/// key still holds it, after every await that built it: a hold or a revocation that landed while
/// the answer was being made wins, for a success and for a failure alike (a failure can tell the
/// seat what the table holds), and a seat that changed hands meanwhile is `unknown_key`.
async fn gated<T>(
    state: &AppState,
    holder: &KeyHash,
    seat: u64,
    answer: Result<T, SeatError>,
) -> Result<T, SeatError> {
    if let Ok(engine) = state.engine() {
        table::withheld_gate(engine, seat, false).await?;
    }
    still_holds(state, holder, seat).await?;
    answer
}

/// Whether the book seats `holder` at `seat` now: a request let in before the seat changed hands
/// (its key left, or the seat went to another phone) is `unknown_key`, and never acts on the seat
/// or is told about it.
pub(crate) fn holds(books: &mut Books, holder: &KeyHash, seat: u64) -> Result<(), SeatError> {
    match books.seat_of(holder) {
        Some(record) if record.seat == seat => Ok(()),
        _ => Err(SeatError::UnknownKey),
    }
}

/// [`holds`], with the book locked for the look only.
pub(crate) async fn still_holds(
    state: &AppState,
    holder: &KeyHash,
    seat: u64,
) -> Result<(), SeatError> {
    holds(state.seats().open().await?.books(), holder, seat)
}

/// The name of the hero `seat` plays, from the hero library; the player's name while it plays
/// none, and the seat's number when nobody holds it now.
fn seat_hero_name(books: &mut Books, seat: u64) -> String {
    let Some(record) = books.record_at(seat).cloned() else {
        return format!("Seat {seat}");
    };
    record
        .hero
        .and_then(|hero| books.hero(hero))
        .map_or(record.name, |hero| hero.name.clone())
}

/// The name of the character `persona`: its persona's own name, else the name of the hero a seat
/// plays as it (before the day made the persona), never its id but as the last resort.
pub(crate) async fn hero_name(state: &Arc<AppState>, persona: &str) -> String {
    if let Ok(own) = crate::persona::generate::load_persona(state, persona).await {
        return own.display_name().to_owned();
    }
    let named = match state.seats().open().await {
        Ok(mut open) => {
            let books = open.books();
            books
                .records()
                .iter()
                .find(|record| record.persona.as_deref() == Some(persona))
                .and_then(|record| record.hero)
                .and_then(|hero| books.hero(hero))
                .map(|hero| hero.name.clone())
        }
        Err(_) => None,
    };
    named.unwrap_or_else(|| persona.to_owned())
}

/// The characters the seats play: the party, who know each other's names from the start.
pub(crate) async fn party_personas(state: &AppState) -> Vec<String> {
    match state.seats().open().await {
        Ok(mut open) => open
            .books()
            .records()
            .iter()
            .filter_map(|record| record.persona.clone())
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// Fallback speaker label when a heard line has a blank or unresolvable internal speaker id.
const UNKNOWN_SPEAKER: &str = "Someone";

/// The name the character `hero` knows the speaker of `line` by: their own name for their own
/// lines, a name they learned, else what the speaker does ("The innkeeper"); the narrator is "The
/// story". The one place a speaker's label is made (the phone's story and its notebook).
pub(crate) async fn speaker_name(state: &Arc<AppState>, hero: &str, line: &StoryLine) -> String {
    speaker_names(state, hero, std::slice::from_ref(line))
        .await
        .pop()
        .unwrap_or_else(|| UNKNOWN_SPEAKER.to_owned())
}

/// [`speaker_name`] of each of `lines`, in order, with the hero's state, stored personas, and
/// seated heroes read once for all of them.
async fn speaker_names(state: &Arc<AppState>, hero: &str, lines: &[StoryLine]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for raw in lines
        .iter()
        .filter(|line| !line.you)
        .filter_map(|line| line.speaker.as_deref())
    {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !ids.iter().any(|existing| existing == trimmed) {
            ids.push(trimmed.to_owned());
        }
    }
    let has_speakers = !ids.is_empty();
    let summaries = crate::persona::summaries_of(state, ids).await;
    // A state that cannot be read knows no names: the speakers are told by what they do.
    let known = known_to(state, hero).await;
    let seated = if has_speakers {
        seated_speaker_names(state).await
    } else {
        BTreeMap::new()
    };
    let own = if lines.iter().any(|line| line.you) {
        Some(hero_name(state, hero).await)
    } else {
        None
    };
    lines
        .iter()
        .map(|line| {
            if line.you {
                return own.clone().unwrap_or_else(|| hero.to_owned());
            }
            let Some(raw) = line.speaker.as_deref() else {
                return "The story".to_owned();
            };
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return UNKNOWN_SPEAKER.to_owned();
            }
            if let Some(summary) = summaries.iter().find(|summary| summary.id == trimmed) {
                return label_for(summary, &known);
            }
            if let Some(display) = seated.get(trimmed) {
                return display.clone();
            }
            if is_opaque_speaker_id(trimmed) {
                UNKNOWN_SPEAKER.to_owned()
            } else {
                trimmed.to_owned()
            }
        })
        .collect()
}

/// Maps seated characters' internal identifiers (`persona`, `hero-<id>`, `seat-<n>`) and display
/// names to their authoritative hero or seat display name in one lock of the seat book.
async fn seated_speaker_names(state: &AppState) -> BTreeMap<String, String> {
    let mut names = BTreeMap::new();
    let Ok(mut open) = state.seats().open().await else {
        return names;
    };
    let books = open.books();
    for record in books.records() {
        let display = record
            .hero
            .and_then(|hero| books.hero(hero))
            .map(|hero| hero.name.trim())
            .filter(|name| !name.is_empty())
            .or_else(|| {
                let name = record.name.trim();
                (!name.is_empty()).then_some(name)
            });
        let Some(display) = display else {
            continue;
        };
        let display = display.to_owned();
        if let Some(persona) = &record.persona {
            names.insert(persona.clone(), display.clone());
        }
        if let Some(hero_id) = record.hero {
            names.insert(format!("hero-{hero_id}"), display.clone());
        }
        names.insert(format!("seat-{}", record.seat), display.clone());
        names.insert(display.clone(), display);
    }
    names
}

/// Whether an unmapped speaker string is an opaque internal identifier (`hero-2`, `seat-1`,
/// `mara_fenwick`, `old-town-smith`) rather than a human display name (`Kaelen`, `Bob Marley`,
/// `Mara Fenwick`).
fn is_opaque_speaker_id(speaker: &str) -> bool {
    let trimmed = speaker.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(char::is_control)
        || !trimmed.chars().any(char::is_alphabetic)
    {
        return true;
    }
    if is_indexed_internal_id(trimmed) {
        return true;
    }
    if !trimmed.chars().any(char::is_whitespace) {
        if trimmed.contains('_') {
            return true;
        }
        let all_lower_slug = trimmed
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
        if all_lower_slug {
            return true;
        }
    }
    false
}

/// Matches internal numbered identifiers such as `hero-2`, `seat-1`, or `npc_3` in any ASCII case.
fn is_indexed_internal_id(text: &str) -> bool {
    let Some((prefix, suffix)) = text.split_once(['-', '_']) else {
        return false;
    };
    !suffix.is_empty()
        && suffix.bytes().all(|byte| byte.is_ascii_digit())
        && matches!(
            prefix.to_ascii_lowercase().as_str(),
            "hero" | "seat" | "npc" | "player" | "actor"
        )
}

/// The ids whose names the character `hero` knows (`persona::known_names`: the names learned, and
/// the party's); none when its state cannot be read.
pub(crate) async fn known_to(state: &Arc<AppState>, hero: &str) -> Vec<String> {
    let party = party_personas(state).await;
    let (reader, hero) = (Arc::clone(state), hero.to_owned());
    run_blocking(
        move || {
            let known =
                crate::persona::known_names(&crate::persona::load_state(&reader, &hero), &party);
            Ok::<_, ()>(known)
        },
        (),
    )
    .await
    .unwrap_or_default()
}

/// What a hero who knows the names `known` calls the persona of `summary`: their name when it is
/// known, else what they do.
pub(crate) fn label_for(summary: &crate::persona::PersonaSummary, known: &[String]) -> String {
    if known.contains(&summary.id) {
        summary.display_name.clone()
    } else {
        unnamed_label(&summary.job)
    }
}

/// What someone whose name the hero has not learned is called: by what they do, as the persona's
/// job says it, without the full stop a job written as a sentence ends with.
fn unnamed_label(job: &str) -> String {
    let job = job.trim();
    format!("The {}", job.strip_suffix('.').unwrap_or(job))
}

/// The story as the character `persona` lives it: their name, the active place, the picture the
/// shared screen shows, the lines heard so far and their own latest thought.
async fn story_of(state: &Arc<AppState>, seat: u64, persona: &str) -> SeatStory {
    let hero = hero_name(state, persona).await;
    let reader = Arc::clone(state);
    // A place that cannot be read is written by `active_place_name`; a stopped task is no place.
    let place = run_blocking(
        move || Ok::<_, ()>(crate::world::active_place_name(&reader)),
        (),
    )
    .await
    .ok()
    .flatten();
    let backdrop = match state.playground().scene_backdrop() {
        Edit::Set(image) => Some(image),
        Edit::Keep | Edit::Clear => None,
    };
    // A close-up cuts away from the room for a while: the thought had on the room stays up.
    let shown = backdrop.as_ref().and_then(|image| match image.plate {
        df_playground::fixture::PlateKind::CloseUp => None,
        _ => Some(image.media.as_str()),
    });
    let thought = state.seats().talk().thought_of(persona, shown);
    let plate = backdrop.map(|image| image.media);
    let heard = state
        .seats()
        .talk()
        .story_lines_for_seat(Some(seat), persona);
    // A speaker is shown by the name the hero knows them by, never by an id; the names are read
    // once for the whole story.
    let names = speaker_names(state, persona, &heard).await;
    let lines = heard
        .into_iter()
        .zip(names)
        .map(|(line, name)| {
            let you = line.you
                || (line.speaker.is_some()
                    && name != UNKNOWN_SPEAKER
                    && !is_opaque_speaker_id(&hero)
                    && name == hero);
            let speaker = match (&line.speaker, you) {
                (None, false) => None,
                (_, true) => Some(hero.clone()),
                (Some(_), false) => Some(name),
            };
            StoryLine {
                you,
                speaker,
                ..line
            }
        })
        .collect();
    SeatStory {
        hero,
        place,
        plate,
        lines,
        thought,
    }
}

/// `seat`'s talking by voice: its own switch, and whether speech to text is set up at all.
fn stt_of(state: &AppState, seat: u64) -> SeatStt {
    SeatStt {
        on: state.seats().talk().stt_on(seat),
        available: state
            .speech()
            .is_some_and(crate::speech::Speech::stt_available),
    }
}

/// The seat's own switch for talking by voice (`SeatAction::Voice`): off until the player turns
/// it on; the host's restart and a seat changing hands turn it off again.
fn set_voice(state: &AppState, seat: u64, on: bool) -> SeatStt {
    state.seats().talk().set_stt(seat, on);
    state.record_line(format!("SEAT stt seat={seat} on={on}"));
    stt_of(state, seat)
}

/// `POST PLAY_SEAT_TRANSCRIBE`: a recording of the seat's player written down through the speech
/// service, with its limits and refusals, while the seat's own switch is on and the playground's
/// STT switch is on too (`Speech::transcribe`, the one gate of a paid transcription: nothing is
/// spent while the dev bar's switch is off). Each one is a `SEAT transcribed
/// seat= ms= chars=` line, so what talking by voice costs shows.
const TRANSCRIBE_RATE_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
const MAX_TRANSCRIBES_PER_WINDOW: usize = 12;
const SEAT_ACTION_RATE_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
const MAX_SEAT_ACTIONS_PER_WINDOW: usize = 30;
const HERO_IMPORT_RATE_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
const MAX_HERO_IMPORTS_PER_WINDOW: usize = 10;
const RATE_LIMIT_PRUNE_THRESHOLD: usize = 64;

pub(crate) fn check_sliding_window<K: Eq + std::hash::Hash>(
    buckets: &std::sync::Mutex<
        std::collections::HashMap<K, std::collections::VecDeque<std::time::Instant>>,
    >,
    key: K,
    window: std::time::Duration,
    max_per_window: usize,
) -> Result<(), u64> {
    let now = std::time::Instant::now();
    let mut guard = buckets.lock().unwrap_or_else(|poison| poison.into_inner());
    if guard.len() > RATE_LIMIT_PRUNE_THRESHOLD {
        guard.retain(|_, hits| {
            while let Some(&oldest) = hits.front() {
                if now.saturating_duration_since(oldest) >= window {
                    hits.pop_front();
                } else {
                    break;
                }
            }
            !hits.is_empty()
        });
    }
    let hits = guard.entry(key).or_default();
    while let Some(&oldest) = hits.front() {
        if now.saturating_duration_since(oldest) >= window {
            hits.pop_front();
        } else {
            break;
        }
    }
    if hits.len() >= max_per_window {
        let retry_after = hits
            .front()
            .map(|&oldest| {
                window
                    .saturating_sub(now.saturating_duration_since(oldest))
                    .as_secs()
                    .max(1)
            })
            .unwrap_or(1);
        return Err(retry_after);
    }
    hits.push_back(now);
    Ok(())
}

type SeatRateBuckets = std::sync::LazyLock<
    std::sync::Mutex<
        std::collections::HashMap<(usize, u64), std::collections::VecDeque<std::time::Instant>>,
    >,
>;

fn allow_seat_transcribe(app_id: usize, seat: u64) -> Result<(), u64> {
    static BUCKETS: SeatRateBuckets =
        std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

    check_sliding_window(
        &BUCKETS,
        (app_id, seat),
        TRANSCRIBE_RATE_WINDOW,
        MAX_TRANSCRIBES_PER_WINDOW,
    )
}

fn allow_seat_action(app_id: usize, seat: u64) -> Result<(), u64> {
    static BUCKETS: SeatRateBuckets =
        std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

    check_sliding_window(
        &BUCKETS,
        (app_id, seat),
        SEAT_ACTION_RATE_WINDOW,
        MAX_SEAT_ACTIONS_PER_WINDOW,
    )
}

fn allow_hero_import(app_id: usize, seat: u64) -> Result<(), u64> {
    static BUCKETS: SeatRateBuckets =
        std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

    check_sliding_window(
        &BUCKETS,
        (app_id, seat),
        HERO_IMPORT_RATE_WINDOW,
        MAX_HERO_IMPORTS_PER_WINDOW,
    )
}

pub(crate) fn rate_limited_response(retry_after_s: u64) -> Response {
    let mut response = axum::response::IntoResponse::into_response((
        axum::http::StatusCode::TOO_MANY_REQUESTS,
        axum::Json(serde_json::json!({
            "error": "rate_limited",
            "retry_after_s": retry_after_s,
        })),
    ));
    if let Ok(value) = HeaderValue::from_str(&retry_after_s.to_string()) {
        response.headers_mut().insert(RETRY_AFTER, value);
    }
    response
}

async fn seat_transcribe(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    use crate::speech::{SpeechError, SpeechFeature};
    let seat = match SeatCaller::of(&state, &headers).await {
        Ok(caller) => caller.seat(),
        Err(error) => return answer_phone::<()>(&state, Err(error)),
    };
    if let Err(error) = check_seat_custody(&state, seat).await {
        return answer_phone::<()>(&state, Err(error));
    }
    if let Err(retry_after_s) = allow_seat_transcribe(Arc::as_ptr(&state) as usize, seat) {
        state.record_line(format!(
            "SEAT transcribe_refused seat={seat} error=rate_limited retry_after_s={retry_after_s}"
        ));
        return rate_limited_response(retry_after_s);
    }
    let speech = state.speech().cloned();
    let result = async {
        if !state.seats().talk().stt_on(seat) {
            return Err(SpeechError::Disabled {
                feature: SpeechFeature::Stt,
            });
        }
        let speech = speech.ok_or(SpeechError::Stopped)?;
        crate::speech::check_content_type(&headers)?;
        let pcm = Vec::from(body);
        crate::blocking::run_tracked(
            state.owned_work(),
            async move { speech.transcribe(pcm, Vec::new()).await },
            SpeechError::Stopped,
        )
        .await
    }
    .await;
    match &result {
        Ok(heard) => state.record_line(format!(
            "SEAT transcribed seat={seat} ms={} chars={}",
            heard.audio_ms,
            heard.text.chars().count()
        )),
        Err(error) => state.record_line(format!(
            "SEAT transcribe_refused seat={seat} error={}",
            error.key()
        )),
    }
    reply(result)
}

/// The player's line, as written, for the seat's character (`SeatAction::Answer`, `Talk`): it
/// answers what the table asks the seat, or is talk of its own, and waits in the seat's inbox for
/// the runner. Anyone the Talk page lists may be spoken to: the people of the scene and the keepers
/// of the place, who stay there while the picture cuts to a close-up.
async fn say_line(
    state: &Arc<AppState>,
    caller: &SeatCaller,
    line: Line,
) -> Result<Option<u64>, SeatError> {
    say_line_with_travel_place(state, caller, line, None).await
}

async fn say_line_with_travel_place(
    state: &Arc<AppState>,
    caller: &SeatCaller,
    mut line: Line,
    travel_place_id: Option<String>,
) -> Result<Option<u64>, SeatError> {
    caller.character()?;
    if let Some(listener) = line.to.as_deref() {
        let Some(resolved) = crate::seat_pages::resolve_listener(state, listener).await else {
            return Err(SeatError::UnknownListener {
                to: listener.to_owned(),
            });
        };
        line.to = Some(resolved);
    }
    let (kind, carded, chars) = (
        line.kind,
        line.thing.is_some(),
        line.text.trim().chars().count(),
    );
    let ask = match travel_place_id {
        Some(place_id) => state.seats().say_travel(caller.seat(), line, place_id)?,
        None => state.seats().say(caller.seat(), line)?,
    };
    let hero_name = {
        state
            .seats()
            .open()
            .await
            .ok()
            .map(|mut open| seat_hero_name(open.books(), caller.seat()))
    };
    let acting_label = hero_name.map_or_else(
        || "Player is acting...".to_owned(),
        |name| format!("{name} is acting..."),
    );
    show_player_action_indicator(
        state,
        Some((acting_label, df_playground::overlay::Glyph::Spinner)),
    )
    .await;
    state.record_line(format!(
        "SEAT said seat={} kind={} ask={} card_thing={carded} chars={chars}",
        caller.seat(),
        match kind {
            SayKind::Answer => "answer",
            SayKind::Talk => "talk",
        },
        ask.map_or_else(|| "-".to_owned(), |ask| ask.to_string()),
    ));
    Ok(ask)
}

/// Resolves the `RoleplayEdit` for `show_player_action_indicator`: a live player turn/action
/// indicator always takes precedence, while clearing restores any in-flight scene-plate banner
/// (`"Painting the scene..."` / `"Updating the scene..."`, `ALPHA-066`) instead of wiping it.
pub(crate) fn roleplay_indicator_edit(
    indicator: Option<(String, df_playground::overlay::Glyph)>,
    active_plate: Option<&'static str>,
) -> df_playground::lobby::change::RoleplayEdit {
    match indicator {
        Some((title, glyph)) => df_playground::lobby::change::RoleplayEdit {
            title: Some(title),
            icon: Some(glyph),
            ..df_playground::lobby::change::RoleplayEdit::default()
        },
        None => match active_plate {
            Some(plate_banner) => df_playground::lobby::change::RoleplayEdit {
                title: Some(plate_banner.to_owned()),
                icon: Some(df_playground::overlay::Glyph::Spinner),
                ..df_playground::lobby::change::RoleplayEdit::default()
            },
            None => df_playground::lobby::change::RoleplayEdit {
                title_remove: true,
                ..df_playground::lobby::change::RoleplayEdit::default()
            },
        },
    }
}

/// Shows or clears the on-screen player action indicator on `/tv` (reusing the existing gold
/// `Roleplay` header banner). Showing a player turn or action cue always takes precedence so a
/// background `"Painting/Updating the scene..."` frame spinner never swallows whose turn it is;
/// clearing restores the active plate-render banner when a scene plate is still rendering
/// (`ALPHA-066`) and clears `roleplay.title` only when no plate render is in flight.
pub(crate) async fn show_player_action_indicator(
    state: &AppState,
    indicator: Option<(String, df_playground::overlay::Glyph)>,
) {
    let active_plate = indicator
        .is_none()
        .then(|| state.narrative().active_plate_indicator())
        .flatten();
    let roleplay = roleplay_indicator_edit(indicator, active_plate);
    let change = SceneChange::Screen {
        edit: df_playground::lobby::change::ScreenEdit::RoleplaySet { roleplay },
    };
    let _ = crate::playground::apply_scene_changes(state, vec![change]).await;
}

/// `POST PLAY_SEAT_ACTION`: everything a seated phone does at the table, one typed action
/// (`SeatAction`) answered with what it came to (`SeatOutcome`) or one refusal of the
/// `SeatActionError` family. Every action carries the phone's id for it (`said`) and is done once
/// (`once`): a repeat is answered as before, a copy sent while it is being done is `in_flight`, the
/// same id with another body is `said_changed`. One `SEAT action seat= action= repeat=` line; a
/// refusal is one `SEAT refused` line.
async fn seat_action(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let caller = match SeatCaller::of(&state, &headers).await {
        // A key that left the table with a Leave is still told that Leave.
        Err(SeatError::UnknownKey) => {
            let result = left_again(&state, &headers, bytes).await;
            if let Err(error) = &result {
                state.record_line(format!("SEAT refused reason={}", error.key()));
            }
            return reply(result);
        }
        Err(error) => {
            let err = SeatActionError::from(error);
            state.record_line(format!("SEAT refused reason={}", err.key()));
            return reply::<SeatOutcome, SeatActionError>(Err(err));
        }
        Ok(caller) => caller,
    };
    let seat = caller.seat();
    if let Err(retry_after_s) = allow_seat_action(Arc::as_ptr(&state) as usize, seat) {
        state.record_line(format!(
            "SEAT action_refused seat={seat} error=rate_limited retry_after_s={retry_after_s}"
        ));
        return rate_limited_response(retry_after_s);
    }
    let result = async {
        let action: SeatAction = read_body(bytes).map_err(SeatError::from)?;
        let holder = caller.record.key.clone();
        let (doer, done) = (Arc::clone(&state), action.clone());
        let answer = once(&state, &holder, seat, action, async move {
            act(&doer, &caller, done).await
        })
        .await;
        // A withheld answer says nothing, and a Leave is its own key's to be told whoever holds
        // the seat now; any other answer goes only to the key that still holds the seat, after
        // every await that made it.
        let own = match &answer {
            Ok(SeatOutcome::Lobby {
                lobby: SeatIntentReply::Left,
            }) => true,
            Err(SeatActionError::Seat(error)) => error.is_withheld(),
            _ => false,
        };
        if !own {
            still_holds(&state, &holder, seat).await?;
        }
        answer
    }
    .await;
    if let Err(error) = &result {
        state.record_line(format!("SEAT refused reason={}", error.key()));
    }
    let unavailable = matches!(
        &result,
        Err(SeatActionError::Buy(refusal)) if refusal.error == PagesErrorKind::StoreUnavailable
    );
    let mut response = reply(result);
    if unavailable {
        // The change was not made; the phone may send the same action again after this long.
        response
            .headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from(STORE_RETRY_AFTER_S));
    }
    response
}

/// How long a phone is told to wait before it sends again an action the table could not save.
const STORE_RETRY_AFTER_S: u32 = 2;

/// The answer to a seat action from a key the book no longer seats: the repeat of the lobby Leave
/// it left the table with (`SeatTalk::left_receipt`), delivered as any answer to that seat is
/// (`delivered`), so a phone whose first answer was withheld or lost is still told its Leave was
/// done; anything else is `unknown_key`.
async fn left_again(
    state: &AppState,
    headers: &HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Result<SeatOutcome, SeatActionError> {
    let key = KeyHash::from_headers(headers)?;
    let Ok(action) = read_body::<SeatAction>(bytes) else {
        return Err(SeatError::UnknownKey.into());
    };
    let Some((seat, before)) = state.seats().talk().left_receipt(&key, &action) else {
        return Err(SeatError::UnknownKey.into());
    };
    let outcome = delivered(state, seat, before.map_err(SeatActionError::from)).await?;
    state.record_line(format!(
        "SEAT action seat={seat} action={} repeat=yes",
        action.key()
    ));
    Ok(outcome)
}

/// A seat action being done: its id is free again when it ends, however it ends (done, refused,
/// or its task stopped).
struct Doing {
    state: Arc<AppState>,
    seat: u64,
    said: u64,
}

impl Drop for Doing {
    fn drop(&mut self) {
        self.state.seats().talk().finish(self.seat, self.said);
    }
}

/// Does `seat`'s `action`, sent by `holder`, once by its `said` id, by `work`: marked as being
/// done in the same step as the look for a repeat of the same key (`SeatTalk::begin`), then done
/// on a task the host tracks (`run_tracked`), so a request the player listener cut off at its
/// deadline still finishes, writes its lines and keeps its outcome for the phone's retry. One
/// `SEAT action seat= action= repeat=` line when done.
async fn once<Work>(
    state: &Arc<AppState>,
    holder: &KeyHash,
    seat: u64,
    action: SeatAction,
    work: Work,
) -> Result<SeatOutcome, SeatActionError>
where
    Work: Future<Output = Result<SeatOutcome, SeatActionError>> + Send + 'static,
{
    let begun = state.seats().talk().begin(seat, holder, &action);
    if let Begun::Before(before) = begun {
        // A stored answer is a delivery like a new one: a seat held or revoked is not given it,
        // whether it is a success or a refusal.
        let outcome = delivered(state, seat, before.map_err(SeatActionError::from)).await?;
        state.record_line(format!(
            "SEAT action seat={seat} action={} repeat=yes",
            action.key()
        ));
        return Ok(outcome);
    }
    let doing = Doing {
        state: Arc::clone(state),
        seat,
        said: action.said(),
    };
    let (gating, holder) = (Arc::clone(state), holder.clone());
    run_tracked(
        state.owned_work(),
        async move {
            let done = work.await;
            if let Ok(outcome) = &done {
                doing.state.record_line(format!(
                    "SEAT action seat={seat} action={} repeat=no",
                    action.key()
                ));
                doing
                    .state
                    .seats()
                    .talk()
                    .remember(seat, &holder, action, outcome.clone());
            }
            drop(doing);
            // Kept first: the phone's retry after the hold is answered from what was done.
            delivered(&gating, seat, done).await
        },
        SeatActionError::Seat(SeatError::NotApplied),
    )
    .await
}

/// `result` as the seat is given it: a seat held or revoked is told the withheld answer in place
/// of a success (`delivery_gate`) and in place of a refusal, which can say what the table holds.
async fn delivered(
    state: &AppState,
    seat: u64,
    result: Result<SeatOutcome, SeatActionError>,
) -> Result<SeatOutcome, SeatActionError> {
    match &result {
        Ok(outcome) => delivery_gate(state, seat, outcome).await?,
        Err(_) => {
            if let Ok(engine) = state.engine() {
                table::withheld_gate(engine, seat, false).await?;
            }
        }
    }
    result
}

/// The delivery check every answer to a seat action passes, new or repeated: an answer for a seat
/// that is held or revoked is withheld (`AppliedWithheld` when the action did something, `Withheld`
/// for a decline). A host with no engine has no fence to check.
async fn delivery_gate(
    state: &AppState,
    seat: u64,
    outcome: &SeatOutcome,
) -> Result<(), SeatActionError> {
    let Ok(engine) = state.engine() else {
        return Ok(());
    };
    let applied = !matches!(
        outcome,
        SeatOutcome::Lobby {
            lobby: SeatIntentReply::Declined { .. }
        }
    );
    Ok(table::withheld_gate(engine, seat, applied).await?)
}

/// Does `action` for the seat of `caller`, by its kind. The caller was let in before awaits of
/// its own (presence): its key must still hold the seat now (`still_holds`), or a phone that left
/// would act on the seat's next holder.
async fn act(
    state: &Arc<AppState>,
    caller: &SeatCaller,
    action: SeatAction,
) -> Result<SeatOutcome, SeatActionError> {
    let seat = caller.seat();
    still_holds(state, &caller.record.key, seat).await?;
    Ok(match action {
        SeatAction::Answer {
            ask,
            text,
            to,
            thing,
            ..
        } => {
            let line = Line {
                text,
                to,
                kind: SayKind::Answer,
                thing,
                ask,
            };
            SeatOutcome::Said {
                ask: say_line(state, caller, line).await?,
            }
        }
        SeatAction::Talk { text, to, .. } => {
            let line = Line {
                text,
                to,
                kind: SayKind::Talk,
                thing: None,
                ask: None,
            };
            SeatOutcome::Said {
                ask: say_line(state, caller, line).await?,
            }
        }
        SeatAction::Lobby { said, step } => SeatOutcome::Lobby {
            lobby: lobby_step(state, &caller.record.key, seat, said, step).await?,
        },
        SeatAction::Hero { hero, .. } => SeatOutcome::Hero {
            seat: choose_hero(state, &caller.record.key, hero).await?,
        },
        SeatAction::Voice { on, .. } => SeatOutcome::Voice {
            stt: set_voice(state, seat, on),
        },
        SeatAction::Host { choice, text, .. } => SeatOutcome::Hosted {
            choice: host_choice(state, seat, choice, text).await?,
        },
        SeatAction::Note { note, .. } => SeatOutcome::Noted {
            note: crate::seat_pages::keep_note(state, caller, note).await?,
        },
        SeatAction::Bag { said, bag } => SeatOutcome::Bag {
            bag: crate::seat_pages::bag_act(state, caller, said, bag).await?,
        },
        SeatAction::Roll { call, .. } => {
            crate::persona::check::answer_pending_roll(state, seat, &call)?;
            state.seats().talk().roll_called(seat, &call);
            SeatOutcome::Rolled { call }
        }
        SeatAction::ShowClue { clue, .. } => SeatOutcome::ClueShown {
            clue: show_clue(state, seat, clue).await?,
        },
        SeatAction::CloseClue { .. } => SeatOutcome::ClueClosed {
            clue: close_clue(state, seat).await?,
        },
        SeatAction::Buy {
            said,
            shop,
            item,
            qty,
        } => SeatOutcome::Bought {
            buy: buy(state, caller, said, &shop, &item, qty).await?,
        },
        SeatAction::Cast {
            spell,
            level,
            as_ritual,
            source,
            ..
        } => SeatOutcome::Cast {
            cast: cast(state, caller, (&spell, level, as_ritual), source.as_deref()).await?,
        },
        SeatAction::Travel { place_id, .. } => SeatOutcome::Traveled {
            place_id: travel_to_place(state, caller, &place_id).await?,
        },
    })
}

/// `SeatAction::Travel`: validates `place_id` against the server-side fog-of-war view of the
/// active [`crate::world::atlas::WorldAtlas`] and submits a structured travel line through
/// `say_line` so the Storyteller narrates the arrival and executes canonical `move_to_known`.
async fn travel_to_place(
    state: &Arc<AppState>,
    caller: &SeatCaller,
    place_id: &str,
) -> Result<String, SeatError> {
    caller.character()?;
    let atlas = state
        .narrative()
        .atlas_snapshot()
        .ok_or_else(|| SeatError::NotReady {
            action: "travel".to_owned(),
        })?;
    let view = atlas.project_for_player();
    let place = view
        .places
        .iter()
        .find(|place| place.id == place_id)
        .ok_or_else(|| SeatError::UnknownThing {
            thing: place_id.to_owned(),
        })?;
    if place.here || !place.reachable {
        return Err(SeatError::NotApplied);
    }
    let open_ask = state.seats().talk().ask_of(caller.seat()).map(|ask| ask.id);
    let via = crate::seat_pages::multi_hop_via_names(&view, &place.id);
    let travel_text = if via.is_empty() {
        format!("Travel to {}", place.name)
    } else {
        format!("Travel to {} (via {})", place.name, via.join(" → "))
    };
    let line = Line {
        text: travel_text,
        to: None,
        kind: if open_ask.is_some() {
            SayKind::Answer
        } else {
            SayKind::Talk
        },
        thing: None,
        ask: open_ask,
    };
    say_line_with_travel_place(state, caller, line, Some(place.id.clone())).await?;
    state.record_line(format!(
        "SEAT travel seat={} place_id={}",
        caller.seat(),
        place.id
    ));
    Ok(place.id.clone())
}

/// `SeatAction::Buy`: the seat's character buys `qty` of `item` from the shop `shop` (its keeper's
/// id) through the inventory's one purchase (`world::inventory::buy`, which moves coins and goods
/// together or nothing, and writes its `INVENTORY buy` line). The keeper must be one of the people
/// here the Shop page draws its shops from (`seat_pages::listener_ids`), else `not_here`; one who
/// keeps no shop is the inventory's `not_a_shop`. A repeat of the action (the same `said`) is
/// answered from the seat's memory and never buys twice.
async fn buy(
    state: &Arc<AppState>,
    caller: &SeatCaller,
    said: u64,
    shop: &str,
    item: &str,
    qty: u32,
) -> Result<BuyDone, SeatActionError> {
    let buyer = caller.character()?;
    // The seat's `said` names this purchase to the world: a repeat of it (the phone sends it again
    // after an answer was lost or a restart) is answered from the first purchase and moves
    // nothing twice.
    let seat = caller.seat();
    let operation = OperationKey::new(
        &format!("seat-{seat}-said-{said}"),
        "buy",
        &caller.record.key,
        &(shop, item, qty),
    )
    .map_err(|_| InventoryError::InvalidOperation)?
    .ordered_by_said(said);
    // What the world answered the first time is answered again, whoever is here now.
    if let Some(bought) = crate::world::recorded_buy(state, &operation)? {
        return Ok(buy_done(bought));
    }
    if !crate::seat_pages::listener_ids(state)
        .await
        .iter()
        .any(|here| here == shop)
    {
        return Err(SeatError::NotHere {
            shop: shop.to_owned(),
        }
        .into());
    }
    // The seat's claim is made now, before the awaits of the purchase, and checked again where
    // the purchase is committed: a hold, a revocation or a pause that lands in between refuses
    // it there, with nothing moved.
    let claim = match state.engine() {
        Ok(engine) => Some(engine.seat_claim(seat).await.map_err(SeatError::from)?),
        Err(_) => None,
    };
    let bought =
        match crate::world::inventory::buy(state, (claim, Some(operation)), buyer, shop, item, qty)
            .await
        {
            Ok(bought) => bought,
            Err(InventoryError::NotSaved {
                cause: WorldCommitError::Withheld,
            }) => {
                if let Ok(engine) = state.engine() {
                    table::withheld_gate(engine, seat, false).await?;
                }
                return Err(SeatError::NotApplied.into());
            }
            Err(error) => return Err(error.into()),
        };
    Ok(buy_done(bought))
}

/// What the phone is told of a purchase.
fn buy_done(bought: crate::world::inventory::Bought) -> BuyDone {
    BuyDone {
        item: bought.item,
        qty: bought.qty,
        price: crate::seat_pages::price_words(bought.price.copper()),
        weight: bought.weight.to_string(),
        capacity: bought.capacity.to_string(),
    }
}

/// The clue board and the clue shown to the table, as the shared screen draws them now.
async fn shown_clues(
    state: &AppState,
) -> Result<(Option<df_playground::clues::ClueBoard>, Option<String>), SeatError> {
    let (mut fixture, _) = crate::playground::shown_fixture(state)
        .await
        .map_err(|_| SeatError::NotApplied)?;
    state.playground().snapshot().scene.apply_to(&mut fixture);
    Ok((fixture.tv.clues, fixture.tv.shown_clue))
}

/// `SeatAction::ShowClue`: the clue `clue` of the board shown goes full screen on the TV, in place
/// of the one shown. One `SEAT clue shown seat= clue=` line.
async fn show_clue(state: &AppState, seat: u64, clue: String) -> Result<String, SeatError> {
    let (board, _) = shown_clues(state).await?;
    let on_board = board.is_some_and(|board| board.notes.iter().any(|note| note.id == clue));
    if !on_board {
        return Err(SeatError::UnknownClue { clue });
    }
    let change = SceneChange::ShowClue { clue: clue.clone() };
    crate::playground::apply_scene_changes(state, vec![change])
        .await
        .map_err(|_| SeatError::NotApplied)?;
    state.record_line(format!("SEAT clue shown seat={seat} clue={clue}"));
    Ok(clue)
}

/// `SeatAction::CloseClue`: the clue shown to the table goes; any seat may close it. One `SEAT
/// clue closed seat= clue=` line.
async fn close_clue(state: &AppState, seat: u64) -> Result<Option<String>, SeatError> {
    let (_, shown) = shown_clues(state).await?;
    let Some(clue) = shown else {
        return Err(SeatError::NoClueShown);
    };
    crate::playground::apply_scene_changes(state, vec![SceneChange::ClearShownClue {}])
        .await
        .map_err(|_| SeatError::NotApplied)?;
    state.record_line(format!("SEAT clue closed seat={seat} clue={clue}"));
    Ok(Some(clue))
}

/// `SeatAction::Cast`: the seat's hero casts `spell` at `level` from the grant of `source`
/// through the rules (`creation::cast_spell_from`, which spends the slot and writes its `RULES
/// cast` line), and the cast waits in the seat's inbox, with its casting time, ability and
/// restriction, for the runner, who hands it to the dungeon master. Refused with nothing spent
/// when no consumer applies a cast (`creation::require_cast_consumer`). One `SEAT cast seat= hero=
/// spell= level= ritual=` line.
async fn cast(
    state: &AppState,
    caller: &SeatCaller,
    (spell, level, as_ritual): (&str, u8, bool),
    source: Option<&str>,
) -> Result<CastDone, SeatActionError> {
    let seat = caller.seat();
    let hero = caller.record.hero.ok_or(SeatError::NoHeroToPlay)?;
    // Nothing is spent unless a consumer will apply the cast (`creation::require_cast_consumer`).
    crate::creation::require_cast_consumer(state.seats().cast_consumer_ready(seat))?;
    let outcome =
        crate::creation::cast_spell_from(state, hero, spell, level, as_ritual, source).await?;
    state.seats().cast(
        seat,
        CastNote {
            spell: outcome.spell.to_owned(),
            name: outcome.name.to_owned(),
            level: outcome.level,
            ritual: outcome.ritual,
            summary: outcome.summary.to_owned(),
            casting_time: outcome.casting_time.clone(),
            ability: outcome.ability.to_owned(),
            restriction: outcome.restriction.map(str::to_owned),
        },
    );
    state.record_line(format!(
        "SEAT cast seat={seat} hero={hero} spell={} level={} ritual={}",
        outcome.spell, outcome.level, outcome.ritual
    ));
    Ok(CastDone {
        spell: outcome.spell.to_owned(),
        name: outcome.name.to_owned(),
        level: outcome.level,
        ritual: outcome.ritual,
        slot_spent: outcome.slot_spent,
        slots_left: outcome.slots_left,
        summary: outcome.summary.to_owned(),
    })
}

/// The hero the player plays at their seat, one of their own (`SeatAction::Hero`).
async fn choose_hero(
    state: &Arc<AppState>,
    key: &KeyHash,
    hero: u64,
) -> Result<SeatCard, SeatError> {
    let mut open = state.seats().open().await?;
    // The day's Start holds the party it claimed: a seat does not change hero under it. Checked
    // while the seat book is held, and the Start reads its party from the book only after its
    // claim, so either this change is in the party the Start reads or it is refused here.
    if crate::creation::start_claimed(state).await {
        return Err(SeatError::NotApplied);
    }
    // A seat's lobby Ready was for the hero it had: it is taken back first, under the same lock,
    // and a Ready that cannot be taken back keeps the old hero (the phone may ask again).
    let playing = open
        .books()
        .seat_of(key)
        .map(|record| (record.seat, record.hero));
    if let Some((seat, _)) = playing {
        check_seat_custody(state, seat).await?;
    }
    if let (Some((seat, current)), Ok(engine)) = (playing, state.engine())
        && current != Some(hero)
        && !matches!(table::take_ready_back(engine, seat).await, Ok(true))
    {
        return Err(SeatError::NotApplied);
    }
    let card = open.books().choose_hero(key, hero)?;
    open.save(Book::Seats).await?;
    drop(open);
    state.record_line(format!("SEAT hero_chosen seat={} hero={hero}", card.seat));
    // A hero locked in before a pack item existed gets it made as it comes to the table; an
    // item being made or that failed is not asked again here (`look pack` makes it again).
    if let Some(look) = state.look()
        && let Err(error) = look
            .make_pack(state, hero, None, |status| *status == PackStatus::Missing)
            .await
    {
        state.record_line(format!(
            "LOOK failed hero={hero} stage=pack cause={}",
            error.key()
        ));
    }
    Ok(card)
}

fn lobby_action(action: LobbyStep) -> LobbyAction {
    match action {
        LobbyStep::Ready => LobbyAction::Ready,
        LobbyStep::Unready => LobbyAction::Unready,
        LobbyStep::Leave => LobbyAction::Leave,
        LobbyStep::Start => LobbyAction::Start,
    }
}

/// Takes `seat` off the table (when the table has it) and out of the book. A phone's Leave names
/// its key (`holder`), which must still hold the seat once the book is locked (`holds`); the dev
/// route (`None`) takes the seat from whoever holds it.
async fn leave(
    state: &AppState,
    holder: Option<&KeyHash>,
    seat: u64,
) -> Result<SeatIntentReply, SeatError> {
    let mut open = state.seats().open().await?;
    if let Some(holder) = holder {
        holds(open.books(), holder, seat)?;
    }
    let engine = state.engine()?;
    let view = table::quiet_view(engine, seat).await?;
    if table::is_seated(&view) {
        match table::act(engine, seat, LobbyAction::Leave).await? {
            ActionResult::Applied => {}
            ActionResult::Declined(reason) => return Ok(SeatIntentReply::Declined { reason }),
            ActionResult::NotApplied => return Err(SeatError::NotApplied),
        }
    }
    open.books().free(seat);
    state.seats().release_host(seat);
    let promoted_host = state.seats().promote_fifo_host(open.books());
    open.save(Book::Seats).await?;
    drop(open);
    state.seats().talk().forget_seat(seat);
    // The seat is out of creation; its hero's finished build is kept for the hero (`creation`).
    crate::creation::release_seat(state, seat).await?;
    state.record_line(format!("SEAT left seat={seat}"));
    if let Some(next_host) = promoted_host {
        state.record_line(format!("SEAT host promoted seat={next_host} source=fifo"));
    }
    // The TV lobby follows the table as it gathers: a seat taken off it goes off the TV now.
    broadcast_lobby_update(state).await;
    Ok(SeatIntentReply::Left)
}

/// Refreshes the TV lobby overlay and wakes connected seat/TV watchers so lobby state changes
/// (Ready, Unready, Leave) appear immediately across all clients.
async fn broadcast_lobby_update(state: &AppState) {
    super::lobby::show(state).await;
    state.announce_change();
}

/// Refreshes an existing `live-state.json` checkpoint on disk so live-session mutations
/// (visual display mode changes, clue pruning) persist atomically across restarts.
/// No-op when no checkpoint exists yet.
fn refresh_existing_checkpoint(state: &AppState) {
    if let Some(checkpoint) = load_checkpoint(state) {
        save_checkpoint(state, &checkpoint);
    }
}

/// A step of the seat in the lobby (`SeatAction::Lobby`): ready, not ready, start the day (the
/// table's scenario runs), leave the table.
async fn lobby_step(
    state: &Arc<AppState>,
    holder: &KeyHash,
    seat: u64,
    said: u64,
    action: LobbyStep,
) -> Result<SeatIntentReply, SeatError> {
    if action == LobbyStep::Leave {
        // Once the game has started the seat is not taken off the table: its player has left the
        // game, and the seat stays reserved for them (`presence`).
        if !table::is_gathering(&table::quiet_view(state.engine()?, seat).await?) {
            super::presence::leave_play(state, seat, now_ms()).await?;
            return Ok(SeatIntentReply::Left);
        }
        return leave(state, Some(holder), seat).await;
    }
    // Start is a host control: refused before anything of the start is claimed or changed, and it
    // waits for live image generation (when required) and the story of the adventure.
    if action == LobbyStep::Start {
        require_host(state, "start", seat)?;
        if state.imagegen_required() && !state.look().is_some_and(|look| look.generates()) {
            state.record_line_and_echo(format!(
                "SEAT start refused reason=imagegen_unavailable seat={seat}"
            ));
            return Ok(SeatIntentReply::Declined {
                reason: crate::imagegen::IMAGEGEN_UNAVAILABLE_MESSAGE.to_owned(),
            });
        }
        super::adventure::require_opening_ready(state, seat)?;
        super::adventure::require_story(state, seat).await?;
    }
    // A seat gone away leaves the lobby first: it neither blocks the start nor joins the day.
    if action == LobbyStep::Start {
        super::presence::sweep(state, now_ms()).await?;
        // A Start the lobby committed whose scenario never launched is launched again, not
        // started a second time.
        if crate::creation::start_committed(state).await {
            // The intent to commit is recorded before the lobby commits. A lobby that still
            // gathers never committed (the host stopped in between): the stale intent is released
            // and this Start goes on as a new one. A lobby that moved on is launched again.
            if table::is_gathering(&table::quiet_view(state.engine()?, seat).await?) {
                // A live intent belongs to the Start that wrote it: only an intent past its lease
                // (a host that stopped) is released.
                if !crate::creation::start_intent_stale(state).await {
                    return Ok(SeatIntentReply::Declined {
                        reason: "A Start is already under way. Wait a moment.".to_owned(),
                    });
                }
                crate::creation::release_start(state).await?;
            } else {
                return relaunch(state, seat).await;
            }
        } else if !table::is_gathering(&table::quiet_view(state.engine()?, seat).await?)
            && let Some(checkpoint) = load_checkpoint(state)
            && checkpoint.in_play
        {
            // Host reconnected and pressed Play while the table is already in play: close any
            // lingering lobby overlay, ensure the live session is resumed, and broadcast the
            // change so all connected ready guest seats transition cleanly into the active view.
            super::room::close_lobby(state).await;
            let _ = super::live_state::restore_and_resume_live_session(state, &checkpoint).await;
            state.announce_change();
            return Ok(SeatIntentReply::Applied);
        }
    }
    // A seat building a hero is ready when its build is submitted (`creation`).
    // If a saved hero fails current rules-version compatibility (`A03`), return a clear,
    // actionable decline explaining the older rules version and how to refresh or re-seat.
    if action == LobbyStep::Ready {
        match crate::creation::ready_waits(state, seat).await {
            Ok(None) => {}
            Ok(Some(reason)) => {
                if let Some(incompatible_reason) =
                    rules_version_incompatibility_message(state, seat, Some(&reason)).await
                {
                    return Ok(decline_rules_version_incompatible(
                        state,
                        seat,
                        incompatible_reason,
                    ));
                }
                return Ok(SeatIntentReply::Declined { reason });
            }
            Err(SeatError::NotApplied) => {
                let incompatible_reason = rules_version_incompatibility_message(state, seat, None)
                    .await
                    .unwrap_or_else(|| {
                        "This saved hero was created under an older rules version and cannot be readied as-is. Open Characters to refresh your hero build, or choose a fresh hero to re-seat.".to_owned()
                    });
                return Ok(decline_rules_version_incompatible(
                    state,
                    seat,
                    incompatible_reason,
                ));
            }
            Err(error) => return Err(error),
        }
    }
    // The day does not start while a build is unfinished. Creation is claimed first, readiness
    // checked and the table marked started in one locked step, so no phone can reopen a draft
    // between the check and the lobby's commit; a lobby that then declines releases the claim.
    let mut claimed = None;
    let mut party = Vec::new();
    if action == LobbyStep::Start {
        match crate::creation::claim_start(state, seat).await? {
            crate::creation::StartClaim::Waits(reason) => {
                return Ok(SeatIntentReply::Declined { reason });
            }
            crate::creation::StartClaim::Claimed(started) => claimed = Some(started),
            crate::creation::StartClaim::NoTable => {}
        }
        // One sequence: claim, then read the party (the Hero action is refused while claimed, and
        // is in this read when it came first), then commit. A party whose heroes are not the ones
        // creation claimed is not launched.
        let read = async {
            let party = start_party(state, now_ms()).await?;
            check_scenario(state, seat, &party).await?;
            Ok::<_, SeatError>(party)
        }
        .await;
        match read {
            Ok(read) => party = read,
            Err(error) => {
                release_claim(state, claimed.is_some()).await;
                return Err(error);
            }
        }
        if claimed.is_some() && !crate::creation::party_matches(state, &party).await {
            release_claim(state, true).await;
            return Ok(SeatIntentReply::Declined {
                reason: "A hero changed while the day was starting. Try Start again.".to_owned(),
            });
        }
    }
    // The commit is recorded durably BEFORE the lobby commits (an intent), so a stop between the
    // two is recoverable either way (see above): a write that fails stops the Start here.
    if claimed.is_some()
        && let Err(error) = crate::creation::mark_committed(
            state,
            party
                .iter()
                .filter_map(|record| record.hero.map(|hero| (record.seat, hero)))
                .collect(),
        )
        .await
    {
        release_claim(state, true).await;
        return Err(error);
    }
    // The seat is still the holder's when the table is asked: the book is held across the
    // submission, as every handoff of a seat holds it, so no other phone takes the seat between
    // this look and the action.
    let acted = async {
        let mut open = state.seats().open().await?;
        holds(open.books(), holder, seat)?;
        table::act_as(state.engine()?, holder, seat, lobby_action(action), said).await
    }
    .await;
    let reply = match acted {
        Ok(ActionResult::Applied) => SeatIntentReply::Applied,
        Ok(ActionResult::Declined(reason)) => SeatIntentReply::Declined { reason },
        Ok(ActionResult::NotApplied) => {
            release_claim(state, claimed.is_some()).await;
            return Err(SeatError::NotApplied);
        }
        Err(error) => {
            release_claim(state, claimed.is_some()).await;
            return Err(error);
        }
    };
    if reply != SeatIntentReply::Applied {
        release_claim(state, claimed.is_some()).await;
    }
    // A Ready the lobby took is for the hero the seat is bound to: else it is taken back.
    if action == LobbyStep::Ready && reply == SeatIntentReply::Applied {
        if !crate::creation::ready_bound(state, seat).await {
            let _ = table::take_ready_back(state.engine()?, seat).await;
            return Ok(SeatIntentReply::Declined {
                reason: "Your hero changed: choose I'm ready again.".to_owned(),
            });
        }
        // Reflect the player's Ready state on the TV lobby immediately; the host then taps
        // Start the game explicitly (even on a solo table).
        broadcast_lobby_update(state).await;
    }
    if action == LobbyStep::Unready && reply == SeatIntentReply::Applied {
        crate::creation::reopen_after_unready(state, seat).await?;
        broadcast_lobby_update(state).await;
    }
    if action == LobbyStep::Start && reply == SeatIntentReply::Applied {
        let scenario = start_scenario(state, seat, party).await;
        super::room::close_lobby(state).await;
        if scenario.is_ok()
            && let Some(started) = claimed
        {
            crate::creation::start_play(state, started).await;
        }
        state.announce_change();
        scenario?;
    }
    Ok(reply)
}

/// Records a rules-version-incompatibility refusal for `seat`, posts the actionable guidance note
/// to the seat's phone, and returns the matching `SeatIntentReply::Declined` response (`A03`).
fn decline_rules_version_incompatible(
    state: &AppState,
    seat: u64,
    reason: String,
) -> SeatIntentReply {
    state.record_line(format!(
        "SEAT ready_refused reason=rules_version_incompatible seat={seat}"
    ));
    state.seats().talk().note(seat, &reason);
    SeatIntentReply::Declined { reason }
}

/// Checks whether `seat`'s currently selected saved hero failed rules-version compatibility
/// (`A03`): true when the hero already has saved `base_picks` that no longer derive under the
/// current rules or was demoted back to draft (`"Finish your hero first"`). Returns a clear,
/// actionable message offering a direct path to refresh in Characters or re-seat.
async fn rules_version_incompatibility_message(
    state: &AppState,
    seat: u64,
    waits_reason: Option<&str>,
) -> Option<String> {
    let mut open = state.seats().open().await.ok()?;
    let books = open.books();
    let hero_id = books.record_at(seat)?.hero?;
    let hero = books.hero(hero_id)?;
    let has_saved_picks = !hero.base_picks.is_empty();
    let picks_incompatible = has_saved_picks
        && df_rules::hero::derive_hero(&format!("hero-{}", hero.id), &hero.name, &hero.base_picks)
            .is_err();
    let demoted_saved_hero = has_saved_picks
        && waits_reason.is_some_and(|reason| reason.contains("Finish your hero first"));
    if !picks_incompatible && !demoted_saved_hero && waits_reason.is_some() {
        return None;
    }
    let hero_name = if hero.name.trim().is_empty() {
        "This saved hero"
    } else {
        hero.name.trim()
    };
    Some(format!(
        "{hero_name} was created under an older rules version and needs a quick refresh before readying. Open Characters to review and re-confirm your hero, or pick a fresh hero to re-seat."
    ))
}

/// That `seat` is the host, else `not_host` and one `SEAT <what> refused reason=not_host seat=`
/// line.
fn require_host(state: &AppState, what: &str, seat: u64) -> Result<(), SeatError> {
    if state.seats().host_seat() == Some(seat) {
        return Ok(());
    }
    state.record_line(format!("SEAT {what} refused reason=not_host seat={seat}"));
    Err(SeatError::NotHost)
}

/// Launches again the scenario of a Start the lobby committed and creation still holds (the host
/// stopped between the commit and the launch, or the launch failed): the party is the seats the
/// lobby seated that are here, and the claim ends only when the launch succeeds.
async fn relaunch(state: &Arc<AppState>, seat: u64) -> Result<SeatIntentReply, SeatError> {
    // Exactly the party the intent recorded, not whoever the seat book shows now.
    let recorded = crate::creation::intent_party(state).await;
    let party: Vec<SeatRecord> = party_of(state, now_ms(), false)
        .await?
        .into_iter()
        .filter(|record| {
            record
                .hero
                .is_some_and(|hero| recorded.contains(&(record.seat, hero)))
        })
        .collect();
    if party.len() != recorded.len() {
        state.record_line(format!(
            "SEAT start_relaunch_refused seat={seat} recorded={} here={}",
            recorded.len(),
            party.len()
        ));
        return Ok(SeatIntentReply::Declined {
            reason: "The party that was starting is not all here. Wait for them.".to_owned(),
        });
    }
    state.record_line(format!(
        "SEAT start_relaunch seat={seat} party={}",
        party.len()
    ));
    start_scenario(state, seat, party).await?;
    super::room::close_lobby(state).await;
    crate::creation::end_launch(state).await;
    state.announce_change();
    Ok(SeatIntentReply::Applied)
}

/// Gives back creation's claim on the day's start when the lobby did not start the day.
async fn release_claim(state: &AppState, claimed: bool) {
    if claimed && let Err(error) = crate::creation::release_start(state).await {
        state.record_line(format!("CREATION release_failed error={}", error.key()));
    }
}

/// The party a Start begins the day for, read while the lobby gathers: the book's records of every
/// seat the lobby has seated and that is not away at `now_ms` (`presence`), in seat order. A seat
/// away never joins, whatever character it is bound to.
pub(crate) async fn start_party(
    state: &AppState,
    now_ms: u64,
) -> Result<Vec<SeatRecord>, SeatError> {
    party_of(state, now_ms, true).await
}

/// The seats that are here and seated, in seat order; those of a lobby that still gathers when
/// `gathering`, else of one that has committed.
async fn party_of(
    state: &AppState,
    now_ms: u64,
    gathering: bool,
) -> Result<Vec<SeatRecord>, SeatError> {
    let mut records = state.seats().open().await?.books().records().to_vec();
    records.sort_by_key(|record| record.seat);
    let engine = state.engine()?;
    let mut party = Vec::with_capacity(records.len());
    for record in records {
        // A held seat is still at the table: the party is the table's, whoever is held.
        let view = table::authoritative(engine, record.seat).await?;
        let here = !super::presence::is_away(record.last_seen_ms, now_ms);
        if table::is_gathering(&view) == gathering && table::is_seated(&view) && here {
            party.push(record);
        }
    }
    Ok(party)
}

/// That the table's scenario, when it has one, can start the day for the whole party: every seat
/// at the table has its hero in the library with its look locked in (`no_hero_to_play` for the
/// seat starting, `party_not_ready` naming another). Checked before the lobby starts (which waits
/// for every seat to be ready), so the table never plays with nothing running.
async fn check_scenario(
    state: &AppState,
    seat: u64,
    party: &[SeatRecord],
) -> Result<(), SeatError> {
    if state.seats().scenario().is_none() {
        return Ok(());
    }
    if !party.iter().any(|record| record.seat == seat) {
        return Err(SeatError::UnknownSeat { seat });
    }
    let mut open = state.seats().open().await?;
    let books = open.books();
    match party
        .iter()
        .find(|record| !books.card_of(record).hero_locked)
    {
        None => Ok(()),
        Some(record) if record.seat == seat => Err(SeatError::NoHeroToPlay),
        Some(record) => Err(SeatError::PartyNotReady { seat: record.seat }),
    }
}

/// The game started from a phone: the table's scenario, when it has one, starts one day for the
/// whole party (every seat at the table, in seat order), and each seat now plays its hero's
/// persona.
async fn start_scenario(
    state: &Arc<AppState>,
    seat: u64,
    party: Vec<SeatRecord>,
) -> Result<(), SeatError> {
    let story_adventure = super::adventure::is_story(state);
    let Some(scenario) = state.seats().scenario() else {
        let mode = super::adventure::mode(state);
        if let super::adventure::AdventureMode::Resume(save_id) = &mode {
            let dir = super::saves::saves_directory(state);
            let lookup = save_id.clone();
            let save = crate::blocking::run_blocking(
                move || super::saves::read_save(&dir, &lookup),
                SeatError::Storage {
                    cause: crate::io_cause::IoCause::Other,
                },
            )
            .await?;
            let seats: Vec<u64> = party.iter().map(|record| record.seat).collect();
            super::saves::restore_live(state, &save, &seats).await?;
            state.seats().set_active_save_id(Some(save.id.clone()));
            state.seats().set_runner_state(Some(save.runner.clone()));
            if let Some(checkpoint) = super::live_state::load_checkpoint(state)
                && super::live_state::restore_and_resume_live_session(state, &checkpoint).await
            {
                return Ok(());
            }
        } else {
            let seats: Vec<u64> = party.iter().map(|record| record.seat).collect();
            let forgotten = state.seats().talk().start_story_clean(&seats);
            if forgotten > 0 {
                state.record_line(format!(
                    "SEAT story_log_cleared seats={} lines={forgotten}",
                    scenario::seats_text(seats.iter().copied())
                ));
            }
        }
        let mode_key = mode.key().to_owned();
        state.narrative().open_opening_scene(state, mode).await;
        let checkpoint = super::live_state::snapshot_from_state(state, &mode_key);
        super::live_state::save_checkpoint(state, &checkpoint);
        let _ = ensure_checkpoint_saved_for_continue(state).await;
        return Ok(());
    };
    let launches = {
        let mut open = state.seats().open().await?;
        let books = open.books();
        let mut launches = Vec::with_capacity(party.len());
        for record in &party {
            let hero = record.hero.and_then(|hero| books.hero(hero));
            let Some(launch) = HeroLaunch::of(record, hero) else {
                let unbound: Vec<(u64, Option<String>)> =
                    party.iter().map(|record| (record.seat, None)).collect();
                drop(open);
                scenario::not_started(state, &unbound, "no_hero").await;
                return Err(SeatError::NotApplied);
            };
            launches.push(launch);
        }
        for launch in &launches {
            books.bind_persona(launch.seat, Some(&persona_of(launch.hero.id)))?;
        }
        open.save(Book::Seats).await?;
        launches
    };
    if launches.is_empty() {
        scenario::not_started(state, &[(seat, None)], "no_party").await;
        return Err(SeatError::NotApplied);
    }
    // A Start is a new adventure: the party's Story pages start clean before the opening is
    // heard (live run 4b: the last story's closing word stood on the phone into the next one).
    let resuming = super::adventure::is_resume(state);
    if !resuming {
        // TODO(DEV-12): a Start test that the seat's view has no line or notice of the day before.
        let seats: Vec<u64> = launches.iter().map(|launch| launch.seat).collect();
        let forgotten = state.seats().talk().start_story_clean(&seats);
        state.record_line(format!(
            "SEAT story_log_cleared seats={} lines={forgotten}",
            scenario::seats_text(seats.iter().copied())
        ));
        // Play the opening stinger + DM intro (with TV-only ElevenLabs TTS) of the
        // story written in the lobby FIRST, then programmatically launch the opening scene runner.
        state
            .narrative()
            .kickoff_story_and_intro(state, story_adventure)
            .await;
    }
    // A day that did not start is not an answered Start: the claim stays, to be launched again.
    let adventure = super::adventure::mode(state);
    if scenario::launch(state, scenario, launches, adventure).await {
        Ok(())
    } else {
        Err(SeatError::NotApplied)
    }
}

/// `POST PLAY_SEAT_VISUAL_MODE`: switches the TV visual display mode (`full_frame`, `collage_pip`,
/// or `collage_strip`), persists it to `live-state.json` when active, and immediately updates the
/// TV storyboard overlay (`SceneChange::Storyboard`). Host-only (`not_host` otherwise).
async fn seat_visual_mode(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let SeatCaller { record } = SeatCaller::of(&state, &headers).await?;
        check_seat_custody(&state, record.seat).await?;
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
async fn room_privacy(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let SeatCaller { record } = SeatCaller::of(&state, &headers).await?;
        check_seat_custody(&state, record.seat).await?;
        let ask: RoomPrivacyRequest = read_body(body).map_err(SeatError::from)?;
        require_host(&state, "privacy", record.seat)?;
        let private = state.seats().set_room_private(ask.private);
        state.record_line(format!(
            "SEAT room_privacy seat={} private={private}",
            record.seat
        ));
        super::lobby::show(&state).await;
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
async fn host_choice(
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
    let gathering = super::lobby::gathering(state).await;
    let on_home = super::lobby::tv_screen_of(state, gathering) == TvScreen::Home;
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
            super::adventure::open_continue(state)
                .await
                .map_err(refuse)?;
        }
        HostChoice::ResumeSave => {
            if !gathering {
                return Err(refuse(SeatError::GameStarted));
            }
            super::adventure::choose_resume(state, seat, text, on_home)
                .await
                .map_err(refuse)?;
        }
        HostChoice::DeleteSave => {
            if !gathering {
                return Err(refuse(SeatError::GameStarted));
            }
            super::adventure::delete_saved(state, seat, text)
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
                super::live_state::clear_checkpoint(state);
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
            super::adventure::new_adventure(state, seat, on_home)
                .await
                .map_err(refuse)?;
        }
        HostChoice::JoinSession => {
            if !gathering {
                return Err(refuse(SeatError::GameStarted));
            }
            if on_home {
                super::room::open_lobby(state).await;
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
            super::adventure::choose(state, seat, choice, text, on_home)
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
                super::room::take_lobby_down(state).await;
                if let Err(error) = super::lobby::show_home(state).await {
                    tv = error.status().as_u16().to_string();
                }
            }
        }
    }
    let shown = super::lobby::tv_screen_of(state, super::lobby::gathering(state).await);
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

/// Snapshots the currently seated party heroes into [`super::saves::SavedHero`] records for
/// durable save capture (`PauseSave` and Continue recovery).
fn current_saved_heroes(books: &Books) -> Vec<super::saves::SavedHero> {
    let mut records = books.records().to_vec();
    records.sort_by_key(|record| record.seat);
    records
        .iter()
        .filter_map(|record| {
            let hero = books.hero(record.hero?)?;
            Some(super::saves::SavedHero {
                hero_id: hero.id,
                persona: record
                    .persona
                    .clone()
                    .unwrap_or_else(|| scenario::persona_of(hero.id)),
                name: hero.name.clone(),
                species: hero.species.clone(),
                class: hero.class.clone(),
                look_key: String::new(),
                portrait: hero.portrait.clone(),
                reference_sheet: hero.pack.sheet.picture().map(str::to_owned),
                vitals: None,
                backstory: hero.backstory.clone(),
                base_backstory: hero.base_backstory.clone(),
                base_picks: hero.base_picks.clone(),
                hero_revision: hero.revision,
            })
        })
        .collect()
}

/// Ensures an active or recovered `live-state.json` checkpoint is materialized in `saves/` so
/// `Continue` reliably lists the adventure even after a disconnect without an explicit Pause &
/// Save. Returns `true` when a save was newly materialized.
async fn ensure_checkpoint_saved_for_continue(state: &Arc<AppState>) -> bool {
    let Some(checkpoint) = load_checkpoint(state) else {
        return false;
    };
    let has_progress = checkpoint.in_play
        || checkpoint.turn_number > 0
        || !checkpoint.heard.is_empty()
        || !checkpoint.story_leads.is_empty();
    if !has_progress {
        return false;
    }
    let dir = super::saves::saves_directory(state);
    let existing = crate::blocking::run_blocking(
        move || Ok::<_, ()>(super::saves::list_summaries(&dir)),
        (),
    )
    .await
    .unwrap_or_default();
    if !existing.is_empty() && state.seats().active_save_id().is_none() {
        return false;
    }
    let heroes = match state.seats().open().await {
        Ok(mut open) => current_saved_heroes(open.books()),
        Err(_) => Vec::new(),
    };
    let save_id = state
        .seats()
        .active_save_id()
        .unwrap_or_else(|| super::saves::new_save_id(now_ms()));
    let runner_state = state.seats().runner_state().unwrap_or_default();
    match super::saves::capture_live(state, save_id, heroes, runner_state, false).await {
        Ok(save) => {
            state.seats().set_active_save_id(Some(save.id));
            true
        }
        Err(_) => false,
    }
}

/// Pauses and saves an active standalone session (without a dev bash `Scenario`): persists the
/// story checkpoint when a story file exists (and flushes table seat state in Free Roam or the
/// lobby), stops the autonomous DM loop, clears live play chrome, posts a clear Storyteller
/// notice, and returns an in-play table cleanly to the gathering lobby.
async fn pause_save_standalone(
    state: &Arc<AppState>,
    host_seat: u64,
    gathering: bool,
) -> Result<(), SeatError> {
    let (party_seats, heroes) = {
        let mut open = state.seats().open().await?;
        let books = open.books();
        let mut records = books.records().to_vec();
        records.sort_by_key(|record| record.seat);
        let party_seats: Vec<(u64, Option<String>)> = records
            .iter()
            .map(|record| (record.seat, record.persona.clone()))
            .collect();
        let heroes = current_saved_heroes(books);
        if gathering {
            open.save(Book::Seats).await?;
        }
        (party_seats, heroes)
    };
    let active_id = state
        .seats()
        .active_save_id()
        .unwrap_or_else(|| super::saves::new_save_id(now_ms()));
    let runner_state = state.seats().runner_state().unwrap_or_default();
    let saved_id =
        match super::saves::capture_live(state, active_id, heroes, runner_state, true).await {
            Ok(save) => Some(save.id),
            Err(SeatError::NothingToContinue) => None,
            Err(error) => return Err(error),
        };
    if !gathering {
        state.narrative().stop_dm_session();
        // Never wipe live checkpoints unless `capture_live` persisted a durable save (`Ok`).
        if saved_id.is_some() {
            super::live_state::clear_checkpoint(state);
        }
        state.seats().set_active_save_id(None);
        state.seats().set_runner_state(None);
        {
            let mut open = state.seats().open().await?;
            let mut changed = false;
            for (seat_id, persona) in &party_seats {
                if persona.is_some() {
                    let _ = open.books().bind_persona(*seat_id, None);
                    changed = true;
                }
            }
            if changed {
                open.save(Book::Seats).await?;
            }
        }
        let notice = if saved_id.is_some() {
            "Adventure paused and saved. Choose Continue from the host menu to resume."
        } else {
            "Session paused and saved. Returned to the table lobby."
        };
        {
            let mut talk = state.seats().talk();
            for (seat_id, _) in &party_seats {
                let _ = talk.drop_talk(*seat_id);
                talk.note(*seat_id, notice);
            }
        }
        let _ = crate::playground::apply_scene_changes(
            state,
            vec![
                SceneChange::ClearStory {},
                SceneChange::ClearClues {},
                SceneChange::ClearInventory {},
            ],
        )
        .await;
        let _ = crate::playground::apply_scene_changes(
            state,
            vec![SceneChange::Screen {
                edit: df_playground::lobby::change::ScreenEdit::RoleplaySet {
                    roleplay: df_playground::lobby::change::RoleplayEdit {
                        title_remove: true,
                        ..df_playground::lobby::change::RoleplayEdit::default()
                    },
                },
            }],
        )
        .await;
        let _ =
            crate::playground::apply_scene_changes(state, vec![SceneChange::PartyClear {}]).await;
        if let Ok(engine) = state.engine() {
            let forced = engine
                .force(crate::engine::request::ForceRequest {
                    machine: df_table::lobby::MACHINE_ID.to_owned(),
                    state: "gathering".to_owned(),
                    payload: None,
                    clear_scene: true,
                })
                .await;
            if forced.is_ok() {
                let _ = crate::creation::release_start(state).await;
                state.seats().renew_code();
                super::room::open_lobby(state).await;
            }
        }
    } else {
        let notice = if saved_id.is_some() {
            "Adventure saved. Choose Continue from the host menu to resume."
        } else {
            "Table state saved. Ready whenever you want to start or continue."
        };
        state.seats().talk().note(host_seat, notice);
    }
    state.record_line_and_echo(format!(
        "SEAT standalone_paused seat={host_seat} gathering={gathering} save={}",
        saved_id.as_deref().unwrap_or("-")
    ));
    state.announce_change();
    Ok(())
}

/// `POST PLAY_SEAT_HOST`: a seated phone sends the host key of the host link. A wrong key is
/// `host_key_mismatch` and a try inside the address's wait `too_many_guesses`, both counted as a
/// wrong room code is (`admit`); another seat hosting is `host_taken`; the host again is answered
/// as the first time. The TV stays on the home screen until the host chooses (`host_choice`). One
/// `SEAT host claimed seat=` or `SEAT host refused reason=wrong_key|taken|too_many_guesses` line.
async fn host_claim(
    State(state): State<Arc<AppState>>,
    connection: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let address = caller_address(connection, &headers);
    let result = async {
        let SeatCaller { record } = SeatCaller::of(&state, &headers).await?;
        check_seat_custody(&state, record.seat).await?;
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
async fn host_skip_seat(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let SeatCaller { record } = SeatCaller::of(&state, &headers).await?;
        check_seat_custody(&state, record.seat).await?;
        if state.seats().host_seat() != Some(record.seat) {
            return Err(SeatError::NotHost);
        }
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
async fn revoke_kicked_seat_in_play(state: &AppState, seat: u64) -> Result<(), SeatError> {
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
async fn host_kick_seat(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let SeatCaller { record } = SeatCaller::of(&state, &headers).await?;
        check_seat_custody(&state, record.seat).await?;
        if state.seats().host_seat() != Some(record.seat) {
            return Err(SeatError::NotHost);
        }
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
        let gathering = match state.engine() {
            Ok(engine) => match engine.intent_view(AudienceSpec::Tv).await {
                Ok(view) => table::is_gathering(&view),
                Err(_) => false,
            },
            Err(_) => true,
        };
        if gathering {
            match leave(&state, None, seat).await? {
                SeatIntentReply::Applied | SeatIntentReply::Left => {}
                SeatIntentReply::Declined { .. } => return Err(SeatError::NotApplied),
            }
            state.battle_session().remove_seat(seat);
            state.announce_change();
        } else {
            super::presence::leave_play(&state, seat, now_ms()).await?;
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
async fn host_launch_battle(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let auth_and_req = async {
        let SeatCaller { record } = SeatCaller::of(&state, &headers).await?;
        check_seat_custody(&state, record.seat).await?;
        if state.seats().host_seat() != Some(record.seat) {
            return Err(SeatError::NotHost);
        }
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
            (
                StatusCode::BAD_GATEWAY,
                axum::Json(serde_json::json!({ "error": error.to_string() })),
            )
                .into_response()
        }
    }
}

/// `POST PLAY_SEAT_HOST_BATTLE_FINISH`: lets the host seat close an active 3D tactical battle
/// overlay and return TV + phones to tabletop play.
async fn host_finish_battle(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let auth = async {
        let SeatCaller { record } = SeatCaller::of(&state, &headers).await?;
        check_seat_custody(&state, record.seat).await?;
        if state.seats().host_seat() != Some(record.seat) {
            return Err(SeatError::NotHost);
        }
        Ok::<_, SeatError>(record.seat)
    }
    .await;
    let host_seat = match auth {
        Ok(seat) => seat,
        Err(error) => return answer_phone::<()>(&state, Err(error)),
    };
    let reply = crate::battle_session::finish_battle(&state, None).await;
    state.record_line_and_echo(format!("SEAT host_battle_finish host={host_seat}"));
    (StatusCode::OK, axum::Json(reply)).into_response()
}

/// Resolves a seated caller from either `x-df-seat-key` header or the `df_seat_key` session cookie.
async fn seat_caller_from_header_or_cookie(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<SeatCaller, SeatError> {
    if headers.contains_key(df_playground::path::SEAT_KEY_HEADER) {
        return SeatCaller::of(state, headers).await;
    }
    if let Some(cookie_key) = crate::state::seat_key_from_headers(headers)
        && let Ok(header_val) = HeaderValue::from_str(cookie_key)
    {
        let mut merged = headers.clone();
        merged.insert(df_playground::path::SEAT_KEY_HEADER, header_val);
        return SeatCaller::of(state, &merged).await;
    }
    SeatCaller::of(state, headers).await
}

/// `POST path::PLAY_SEAT_BATTLE_INITIATIVE`: allows any seated player in live play to roll
/// initiative and launch a 3D tactical battle immediately (`ALPHA-129`).
async fn seat_roll_initiative(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let caller = match seat_caller_from_header_or_cookie(&state, &headers).await {
        Ok(caller) => caller,
        Err(error) => {
            state.record_line(format!("SEAT refused reason={}", error.key()));
            let status = match error {
                SeatError::MissingKey
                | SeatError::InvalidKey
                | SeatError::UnknownKey
                | SeatError::UnknownSeat { .. } => StatusCode::UNAUTHORIZED,
                _ => error.status(),
            };
            return (
                status,
                axum::Json(serde_json::json!({ "error": error.to_string() })),
            )
                .into_response();
        }
    };
    let seat = caller.record.seat;
    if let Err(error) = check_seat_custody(&state, seat).await {
        state.record_line(format!("SEAT refused reason={}", error.key()));
        return (
            StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({ "error": error.to_string() })),
        )
            .into_response();
    }
    let engine = match state.engine() {
        Ok(engine) => engine,
        Err(_) => {
            return (
                StatusCode::CONFLICT,
                axum::Json(serde_json::json!({
                    "error": "The table is not playing right now."
                })),
            )
                .into_response();
        }
    };
    let view = match table::quiet_view(engine, seat).await {
        Ok(view) => view,
        Err(error) => {
            state.record_line(format!("SEAT refused reason={}", error.key()));
            return (
                StatusCode::FORBIDDEN,
                axum::Json(serde_json::json!({ "error": error.to_string() })),
            )
                .into_response();
        }
    };
    if table::is_gathering(&view) {
        return (
            StatusCode::CONFLICT,
            axum::Json(serde_json::json!({
                "error": "Start the adventure before rolling initiative."
            })),
        )
            .into_response();
    }
    if !table::is_seated(&view) {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({
                "error": "Your seat is not currently seated at the table."
            })),
        )
            .into_response();
    }
    let req: HostBattleLaunchBody = match body {
        Ok(raw) if raw.iter().all(u8::is_ascii_whitespace) => HostBattleLaunchBody::default(),
        other => match read_body(other) {
            Ok(parsed) => parsed,
            Err(error) => {
                let seat_err = SeatError::from(error);
                state.record_line(format!("SEAT refused reason={}", seat_err.key()));
                return (
                    seat_err.status(),
                    axum::Json(serde_json::json!({ "error": seat_err.to_string() })),
                )
                    .into_response();
            }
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
        Err(crate::battle_session::BattleSessionError::AlreadyActive) => (
            StatusCode::CONFLICT,
            axum::Json(serde_json::json!({
                "error": "A 3D battle is already in progress."
            })),
        )
            .into_response(),
        Err(error) => {
            state.record_line_and_echo(format!(
                "SEAT battle_initiative_failed seat={seat} cause={error}"
            ));
            (
                StatusCode::BAD_GATEWAY,
                axum::Json(serde_json::json!({ "error": error.to_string() })),
            )
                .into_response()
        }
    }
}

/// `POST PLAY_HERO_CHRONICLE`: player's end-of-run choice to keep the adventure's story (and
/// optionally earned loot/progression) in their saved hero's backstory, or discard it ("it never
/// happened").
async fn hero_chronicle(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let SeatCaller { record } = SeatCaller::of(&state, &headers).await?;
        check_seat_custody(&state, record.seat).await?;
        let decision: ChronicleDecision = read_body(bytes)?;
        let offer = state
            .seats()
            .scenario()
            .and_then(|scenario| scenario.take_pending_chronicle(record.seat))
            .ok_or(SeatError::NotApplied)?;
        let mut open = state.seats().open().await?;
        let card = if decision.keep_story {
            let entry = HeroChronicleEntry {
                adventure_id: offer.adventure_id,
                title: offer.title,
                summary: offer.summary,
                recorded_at_ms: now_ms(),
                fears_and_scars: offer.fears_and_scars,
            };
            let carry = decision.keep_items.then_some(offer.earned_carry_over);
            let card = open
                .books()
                .append_chronicle(&record.key, offer.hero_id, entry, carry)?;
            open.save(Book::Heroes).await?;
            card
        } else {
            open.books()
                .heroes_of(&record.key)?
                .into_iter()
                .find(|hero| hero.id == offer.hero_id)
                .ok_or(SeatError::UnknownHero {
                    hero: offer.hero_id,
                })?
        };
        drop(open);
        state.record_line(format!(
            "SEAT hero_chronicle seat={} hero={} kept={} items={}",
            record.seat, offer.hero_id, decision.keep_story, decision.keep_items
        ));
        Ok::<_, SeatError>(card)
    }
    .await;
    answer_phone(&state, result)
}

/// `POST PLAY_HERO_RENAME`: renames an owned saved hero.
async fn hero_rename(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let SeatCaller { record } = SeatCaller::of(&state, &headers).await?;
        check_seat_custody(&state, record.seat).await?;
        let HeroRenameRequest { hero, name } = read_body(bytes)?;
        let name = checked_name(&name)?;
        let mut open = state.seats().open().await?;
        let previous_mirror = open.books().hero(hero).and_then(|existing| {
            existing.account_id.clone().map(|account_id| {
                (
                    account_id,
                    existing.name.clone(),
                    existing.species.clone(),
                    existing.class.clone(),
                )
            })
        });
        let card = open
            .books()
            .rename_hero(&record.key, hero, name.to_owned())?;
        open.save(Book::Heroes).await?;
        drop(open);
        if let Some((account_id, old_name, species, class)) = previous_mirror
            && !old_name.eq_ignore_ascii_case(&card.name)
        {
            let dir = state.seats().directory().to_path_buf();
            let _ = run_blocking(
                move || {
                    super::book::remove_account_hero_mirror(
                        &dir,
                        &account_id,
                        &old_name,
                        &species,
                        &class,
                    );
                    Ok::<_, ()>(())
                },
                (),
            )
            .await;
        }
        state.record_line(format!(
            "SEAT hero_renamed seat={} hero={hero}",
            record.seat
        ));
        Ok::<_, SeatError>(card)
    }
    .await;
    answer_phone(&state, result)
}

/// `POST PLAY_HERO_DELETE`: deletes an owned saved hero (refused while in active play).
async fn hero_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let SeatCaller { record } = SeatCaller::of(&state, &headers).await?;
        check_seat_custody(&state, record.seat).await?;
        let HeroDeleteRequest { hero } = read_body(bytes)?;
        let gathering = match state.engine() {
            Ok(engine) => match engine.intent_view(AudienceSpec::Tv).await {
                Ok(view) => table::is_gathering(&view),
                Err(_) => false,
            },
            Err(_) => true,
        };
        if !gathering && record.hero == Some(hero) {
            return Err(SeatError::NotApplied);
        }
        let mut open = state.seats().open().await?;
        let deleted_mirror = open.books().hero(hero).and_then(|existing| {
            existing.account_id.clone().map(|account_id| {
                (
                    account_id,
                    existing.name.clone(),
                    existing.species.clone(),
                    existing.class.clone(),
                )
            })
        });
        open.books().delete_hero(&record.key, hero)?;
        open.save(Book::Seats).await?;
        open.save(Book::Heroes).await?;
        let heroes = open.books().heroes_of(&record.key)?;
        drop(open);
        if let Some((account_id, name, species, class)) = deleted_mirror {
            let dir = state.seats().directory().to_path_buf();
            let _ = run_blocking(
                move || {
                    super::book::remove_account_hero_mirror(
                        &dir,
                        &account_id,
                        &name,
                        &species,
                        &class,
                    );
                    Ok::<_, ()>(())
                },
                (),
            )
            .await;
        }
        state.record_line(format!(
            "SEAT hero_deleted seat={} hero={hero}",
            record.seat
        ));
        Ok::<_, SeatError>(HeroesReply { heroes })
    }
    .await;
    answer_phone(&state, result)
}

/// `POST PLAY_HERO_EXPORT`: exports an owned hero as a portable `DFHERO1:...` passport code.
async fn hero_export(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let SeatCaller { record } = SeatCaller::of(&state, &headers).await?;
        check_seat_custody(&state, record.seat).await?;
        let HeroExportRequest { hero } = read_body(bytes)?;
        let mut open = state.seats().open().await?;
        let code = open.books().export_hero(&record.key, hero)?;
        drop(open);
        state.record_line(format!(
            "SEAT hero_exported seat={} hero={hero}",
            record.seat
        ));
        Ok::<_, SeatError>(HeroPassportReply { hero, code })
    }
    .await;
    answer_phone(&state, result)
}

/// `POST PLAY_HERO_IMPORT`: imports a portable `DFHERO1:...` passport into the caller's library.
async fn hero_import(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let SeatCaller { record } = match SeatCaller::of(&state, &headers).await {
        Ok(caller) => caller,
        Err(error) => {
            return answer_phone::<df_playground::seat::wire::HeroCard>(&state, Err(error));
        }
    };
    if let Err(error) = check_seat_custody(&state, record.seat).await {
        return answer_phone::<df_playground::seat::wire::HeroCard>(&state, Err(error));
    }
    if let Err(retry_after_s) = allow_hero_import(Arc::as_ptr(&state) as usize, record.seat) {
        state.record_line(format!(
            "SEAT hero_import_refused seat={} error=rate_limited retry_after_s={retry_after_s}",
            record.seat
        ));
        return rate_limited_response(retry_after_s);
    }
    let result = async {
        let HeroImportRequest { code } = read_body(bytes)?;
        let mut open = state.seats().open().await?;
        let card = open.books().import_hero(&record.key, &code, now_ms())?;
        open.save(Book::Heroes).await?;
        drop(open);
        state.record_line(format!(
            "SEAT hero_imported seat={} hero={}",
            record.seat, card.id
        ));
        Ok::<_, SeatError>(card)
    }
    .await;
    answer_phone(&state, result)
}

/// `POST PLAY_HERO_ACCOUNT`: links an owned hero (and the caller's seat, when upgrading from a
/// guest seat via a signed `DFACCT1:` grant) to a server-verified DungeonFlux account identifier.
/// Arbitrary unverified raw `account_id` strings are refused with `403 Forbidden`.
async fn hero_account_link(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let result = async {
        let SeatCaller { record } = SeatCaller::of(&state, &headers).await?;
        check_seat_custody(&state, record.seat).await?;
        let HeroAccountLinkRequest { hero, account_id } = read_body(bytes)?;
        let secret = df_campaign::account_grant::secret_from_env();
        let verified = VerifiedAccountId::resolve(
            record.account_id.as_deref(),
            &account_id,
            secret.as_deref(),
            now_ms(),
        )?;
        let mut open = state.seats().open().await?;
        let card = open
            .books()
            .link_seat_hero_account(&record.key, hero, &verified)?;
        open.save(Book::Seats).await?;
        open.save(Book::Heroes).await?;
        drop(open);
        state.record_line(format!(
            "SEAT hero_account_linked seat={} hero={hero}",
            record.seat
        ));
        Ok::<_, SeatError>(card)
    }
    .await;
    let forbidden = matches!(result, Err(SeatError::NotApplied));
    let mut response = answer_phone(&state, result);
    if forbidden {
        *response.status_mut() = StatusCode::FORBIDDEN;
    }
    response
}

fn pool_view_for(snapshot: &crate::spend::SessionPoolSnapshot, payer_id: &str) -> SessionPoolView {
    // Privacy guardrail: never expose other players' raw account_ids or individual contribution
    // amounts to other seats by default.
    SessionPoolView {
        balance_micro_usd: snapshot.pool_balance_micro_usd,
        total_contributed_micro_usd: snapshot.total_contributed_micro_usd,
        total_billed_micro_usd: snapshot.total_billed_micro_usd,
        profit_margin_bps: snapshot.profit_margin_bps,
        enforced: snapshot.enforced,
        your_account_balance_micro_usd: snapshot.account_balances.get(payer_id).copied(),
        your_contributed_micro_usd: snapshot.contributions.get(payer_id).copied().unwrap_or(0),
        contributors: Vec::new(),
    }
}

/// `GET PLAY_SEAT_POOL`: returns the shared session pool status for any seated player (host or
/// non-host).
async fn seat_pool(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let result = async {
        let SeatCaller { record } = SeatCaller::of(&state, &headers).await?;
        check_seat_custody(&state, record.seat).await?;
        let payer_id = record
            .account_id
            .clone()
            .unwrap_or_else(|| format!("seat-{}", record.seat));
        let snapshot = state.spend().snapshot();
        Ok::<_, SeatError>(pool_view_for(&snapshot, &payer_id))
    }
    .await;
    answer_phone(&state, result)
}

/// `POST PLAY_SEAT_POOL_CONTRIBUTE`: lets any seated player (host or non-host) contribute funds
/// from their player account balance into the shared session pool.
async fn seat_pool_contribute(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Response {
    let mut conflict_error: Option<(&'static str, String)> = None;
    let result = async {
        let SeatCaller { record } = SeatCaller::of(&state, &headers).await?;
        check_seat_custody(&state, record.seat).await?;
        let PoolContributeRequest {
            amount_cents,
            operation_id,
        } = read_body(bytes)?;
        let payer_id = record
            .account_id
            .clone()
            .unwrap_or_else(|| format!("seat-{}", record.seat));
        let require_backed = state.spend().enforced() || cfg!(not(feature = "dev-surfaces"));
        if require_backed
            && record.account_id.is_none()
            && state.spend().account_balance(&payer_id).is_none()
        {
            state.record_line(format!(
                "SEAT pool_contribute_refused seat={} payer={payer_id} \
                 amount_cents={amount_cents} reason=unbacked_guest",
                record.seat
            ));
            return Err(SeatError::NotApplied);
        }
        let snapshot = match state.spend().contribute_idempotent(
            &payer_id,
            amount_cents,
            operation_id.as_deref(),
        ) {
            Ok(snapshot) => snapshot,
            Err(error @ crate::spend::PoolContributeError::IdempotencyConflict { .. }) => {
                state.record_line(format!(
                    "SEAT pool_contribute_refused seat={} payer={payer_id} \
                     amount_cents={amount_cents} reason={error:?}",
                    record.seat
                ));
                conflict_error = Some(("idempotency_conflict", error.to_string()));
                return Err(SeatError::NotApplied);
            }
            Err(
                error @ crate::spend::PoolContributeError::InsufficientAccountBalance {
                    available_micro_usd,
                    ..
                },
            ) => {
                state.record_line(format!(
                    "SEAT pool_contribute_refused seat={} payer={payer_id} \
                     amount_cents={amount_cents} reason={error:?}",
                    record.seat
                ));
                let cents = available_micro_usd / df_commerce::margin::MICRO_USD_PER_CENT;
                let dollars = cents / 100;
                let rem_cents = cents % 100;
                conflict_error = Some((
                    "insufficient_account_balance",
                    format!(
                        "Insufficient account credit (${dollars}.{rem_cents:02} available) — \
                         add credit on your dashboard."
                    ),
                ));
                return Err(SeatError::NotApplied);
            }
            Err(error @ crate::spend::PoolContributeError::BalanceCapExceeded { .. }) => {
                state.record_line(format!(
                    "SEAT pool_contribute_refused seat={} payer={payer_id} \
                     amount_cents={amount_cents} reason={error:?}",
                    record.seat
                ));
                conflict_error = Some(("balance_cap_exceeded", error.to_string()));
                return Err(SeatError::NotApplied);
            }
            Err(error) => {
                state.record_line(format!(
                    "SEAT pool_contribute_refused seat={} payer={payer_id} \
                     amount_cents={amount_cents} reason={error:?}",
                    record.seat
                ));
                return Err(SeatError::NotApplied);
            }
        };
        state.record_line_and_echo(format!(
            "SEAT pool_contributed seat={} payer={payer_id} amount_cents={amount_cents} \
             pool_balance_micro_usd={}",
            record.seat, snapshot.pool_balance_micro_usd
        ));
        Ok::<_, SeatError>(pool_view_for(&snapshot, &payer_id))
    }
    .await;
    if let Some((code, message)) = conflict_error {
        return axum::response::IntoResponse::into_response((
            axum::http::StatusCode::CONFLICT,
            axum::Json(serde_json::json!({
                "outcome": "rejected",
                "error": {
                    "error": code,
                    "message": message,
                },
                "message": message,
            })),
        ));
    }
    answer_phone(&state, result)
}

/// Maximum visual evidence images generated per clue via the player button (`ALPHA-125`).
const MAXIMUM_GENERATED_PICTURES_PER_CLUE: usize = 3;
/// Maximum visual evidence images generated across one session (`ALPHA-125`).
const MAXIMUM_CLUE_ILLUSTRATIONS_PER_SESSION: u32 = 12;
/// Maximum concurrent clue illustration waiter tasks tracked globally.
const MAXIMUM_CONCURRENT_CLUE_ILLUSTRATIONS: usize = 4;
/// Bounded wait for a metered clue evidence illustration before giving up on board attachment.
const CLUE_ILLUSTRATE_TIMEOUT: Duration = Duration::from_secs(120);

static CLUE_ILLUSTRATE_TASKS: OnceLock<Mutex<Vec<JoinHandle<()>>>> = OnceLock::new();

type ClueRouteErr = (StatusCode, String);

fn clue_error_response(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        axum::Json(serde_json::json!({ "error": message.into() })),
    )
        .into_response()
}

/// Authenticates a seated caller for clue management endpoints.
async fn clue_route_seat(state: &Arc<AppState>, headers: &HeaderMap) -> Result<u64, ClueRouteErr> {
    let caller = match seat_caller_from_header_or_cookie(state, headers).await {
        Ok(caller) => caller,
        Err(error) => {
            state.record_line(format!("SEAT refused reason={}", error.key()));
            let status = match error {
                SeatError::MissingKey
                | SeatError::InvalidKey
                | SeatError::UnknownKey
                | SeatError::UnknownSeat { .. } => StatusCode::UNAUTHORIZED,
                _ => error.status(),
            };
            return Err((status, error.to_string()));
        }
    };
    let seat = caller.record.seat;
    if let Err(error) = check_seat_custody(state, seat).await {
        state.record_line(format!("SEAT refused reason={}", error.key()));
        return Err((StatusCode::FORBIDDEN, error.to_string()));
    }
    Ok(seat)
}

/// Loads the live clue notes (reconciled with persisted `clues-state.json`) and any currently
/// projected TV `shown_clue` id.
async fn load_live_clues_and_state(
    state: &Arc<AppState>,
) -> Result<(Vec<ClueNote>, Option<String>, PersistedCluesState), ClueRouteErr> {
    let (board, shown) = shown_clues(state)
        .await
        .map_err(|error| (error.status(), error.to_string()))?;
    let reader = Arc::clone(state);
    let saved = run_blocking(move || Ok::<_, ()>(load_clues_state(&reader)), ())
        .await
        .unwrap_or_default();
    let board_notes = board.map(|board| board.notes).unwrap_or_default();
    let (notes, _) = saved.reconcile_board_notes_with_policy(
        &board_notes,
        &df_roleplay_script::JournalPolicyOutput::default(),
    );
    Ok((notes, shown, saved))
}

/// Persists `clues_state` atomically, prunes `live-state.json` leads if present, pushes the live
/// clue board (and optional `shown_clue` update) to TV and phones, and wakes listeners.
async fn commit_clue_board(
    state: &Arc<AppState>,
    notes: Vec<ClueNote>,
    mut clues_state: PersistedCluesState,
    shown_update: Option<SceneChange>,
) -> Result<Vec<ClueNote>, ClueRouteErr> {
    clues_state.notes = notes.clone();
    let writer = Arc::clone(state);
    let persisted = clues_state.clone();
    let _ = run_blocking(
        move || {
            save_clues_state(&writer, &persisted);
            refresh_existing_checkpoint(&writer);
            Ok::<_, ()>(())
        },
        (),
    )
    .await;

    let mut changes = Vec::with_capacity(2);
    if notes.is_empty() {
        changes.push(SceneChange::ClearClues {});
    } else {
        changes.push(SceneChange::Clues {
            notes: notes.clone(),
        });
    }
    if let Some(update) = shown_update {
        changes.push(update);
    }
    crate::playground::apply_scene_changes(state, changes)
        .await
        .map_err(|_| {
            (
                StatusCode::CONFLICT,
                "Could not update clue board.".to_owned(),
            )
        })?;
    state.announce_change();
    Ok(notes)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    crate::seat::live_state::truncate_clue_text(text, max_chars)
}

fn clue_media_stem(clue_id: &str, ordinal: usize) -> String {
    let mut slug = String::with_capacity(24);
    for ch in clue_id.chars() {
        if slug.len() >= 24 {
            break;
        }
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if (ch == '-' || ch == '_' || ch == ' ') && !slug.ends_with('-') && !slug.is_empty()
        {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "item" } else { slug };
    let stamp = now_ms() % 1_000_000;
    format!("clue-{slug}-{ordinal}-{stamp}")
}

fn build_clue_evidence_prompt(note: &ClueNote) -> String {
    let title = truncate_chars(note.name.trim(), 120);
    let detail = truncate_chars(
        note.detail.trim(),
        crate::seat::live_state::MAXIMUM_CLUE_DETAIL_CHARS,
    );
    let subject = if detail.is_empty() {
        title
    } else {
        format!("{title} ({detail})")
    };
    format!(
        concat!(
            "Live-action 35mm forensic tabletop prop photograph of physical medieval-fantasy ",
            "evidence: {subject}. Overhead or close-up 50mm film insert shot resting on dark ",
            "weathered wood or rough linen under warm practical candlelight, natural shallow ",
            "depth of field, crisp tactile wear, wax seals, ink smudges, and period materials; ",
            "no modern objects, no hero proper names printed on signs or labels, strictly PG-13 ",
            "with no gore or explicit content. Unretouched real 35mm film photograph, NOT a ",
            "painting, illustration, concept art, digital art, anime, or 3D CGI render."
        ),
        subject = subject
    )
}

/// `POST PLAY_SEAT_CLUES_DELETE`: removes a clue from the live TV & phone clue board, records its
/// normalized id/title + snapshot in `clues-state.json` (and prunes matching `story_leads` in
/// `live-state.json`), and broadcasts the updated board immediately (`ALPHA-126`).
async fn seat_clue_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let seat = match clue_route_seat(&state, &headers).await {
        Ok(seat) => seat,
        Err((status, msg)) => return clue_error_response(status, msg),
    };
    let req: ClueDeleteRequest = match read_body(body) {
        Ok(parsed) => parsed,
        Err(error) => {
            let seat_err = SeatError::from(error);
            state.record_line(format!("SEAT refused reason={}", seat_err.key()));
            return clue_error_response(seat_err.status(), seat_err.to_string());
        }
    };
    let clue_id = req.clue_id.trim().to_owned();
    if clue_id.is_empty() {
        return clue_error_response(StatusCode::BAD_REQUEST, "A clue id is required.");
    }
    let (mut notes, shown, mut clues_state) = match load_live_clues_and_state(&state).await {
        Ok(loaded) => loaded,
        Err((status, msg)) => return clue_error_response(status, msg),
    };
    let Some(pos) = notes.iter().position(|note| note.id == clue_id) else {
        let error = SeatError::UnknownClue { clue: clue_id };
        state.record_line(format!("SEAT refused reason={}", error.key()));
        return clue_error_response(error.status(), error.to_string());
    };
    let removed = notes.remove(pos);
    clues_state.record_dismissed(removed, seat);
    let shown_update =
        (shown.as_deref() == Some(clue_id.as_str())).then_some(SceneChange::ClearShownClue {});
    let remaining = match commit_clue_board(&state, notes, clues_state, shown_update).await {
        Ok(updated) => updated.len(),
        Err((status, msg)) => return clue_error_response(status, msg),
    };
    state.record_line(format!("SEAT clue deleted seat={seat} clue={clue_id}"));
    (
        StatusCode::OK,
        axum::Json(ClueDeleteReply { clue_id, remaining }),
    )
        .into_response()
}

/// `POST PLAY_SEAT_CLUES_RESTORE`: restores a previously dismissed clue from `clues-state.json`
/// with all already-generated evidence pictures intact at zero credit cost (`ALPHA-126`).
async fn seat_clue_restore(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let seat = match clue_route_seat(&state, &headers).await {
        Ok(seat) => seat,
        Err((status, msg)) => return clue_error_response(status, msg),
    };
    let req: ClueRestoreRequest = match read_body(body) {
        Ok(parsed) => parsed,
        Err(error) => {
            let seat_err = SeatError::from(error);
            state.record_line(format!("SEAT refused reason={}", seat_err.key()));
            return clue_error_response(seat_err.status(), seat_err.to_string());
        }
    };
    let clue_id = req.clue_id.trim().to_owned();
    let (mut notes, _, mut clues_state) = match load_live_clues_and_state(&state).await {
        Ok(loaded) => loaded,
        Err((status, msg)) => return clue_error_response(status, msg),
    };
    let Some(record) = clues_state.take_dismissed(&clue_id) else {
        let error = SeatError::UnknownClue { clue: clue_id };
        state.record_line(format!("SEAT refused reason={}", error.key()));
        return clue_error_response(error.status(), error.to_string());
    };
    let Some(restored) = record.snapshot else {
        let error = SeatError::UnknownClue { clue: clue_id };
        return clue_error_response(error.status(), error.to_string());
    };
    if !notes.iter().any(|existing| existing.id == restored.id) && notes.len() < MAXIMUM_CLUE_NOTES
    {
        notes.push(restored.clone());
    }
    let total = match commit_clue_board(&state, notes, clues_state, None).await {
        Ok(updated) => updated.len(),
        Err((status, msg)) => return clue_error_response(status, msg),
    };
    state.record_line(format!("SEAT clue restored seat={seat} clue={clue_id}"));
    (
        StatusCode::OK,
        axum::Json(ClueRestoreReply {
            clue: restored,
            total,
        }),
    )
        .into_response()
}

/// `POST PLAY_SEAT_CLUES_COMBINE`: merges 2+ active clues into one consolidated `ClueNote`
/// preserving all attached evidence pictures deduplicated and updating TV & phones (`ALPHA-135`).
async fn seat_clue_combine(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let seat = match clue_route_seat(&state, &headers).await {
        Ok(seat) => seat,
        Err((status, msg)) => return clue_error_response(status, msg),
    };
    let req: ClueCombineRequest = match read_body(body) {
        Ok(parsed) => parsed,
        Err(error) => {
            let seat_err = SeatError::from(error);
            state.record_line(format!("SEAT refused reason={}", seat_err.key()));
            return clue_error_response(seat_err.status(), seat_err.to_string());
        }
    };
    let mut unique_ids: Vec<String> = Vec::new();
    for id in req.clue_ids {
        let trimmed = id.trim();
        if !trimmed.is_empty() && !unique_ids.iter().any(|existing| existing == trimmed) {
            unique_ids.push(trimmed.to_owned());
        }
    }
    if unique_ids.len() < 2 {
        return clue_error_response(
            StatusCode::BAD_REQUEST,
            "Select at least two clues to combine.",
        );
    }
    let (notes, shown, mut clues_state) = match load_live_clues_and_state(&state).await {
        Ok(loaded) => loaded,
        Err((status, msg)) => return clue_error_response(status, msg),
    };
    let mut selected: Vec<&ClueNote> = Vec::with_capacity(unique_ids.len());
    for id in &unique_ids {
        let Some(note) = notes.iter().find(|note| &note.id == id) else {
            let error = SeatError::UnknownClue { clue: id.clone() };
            state.record_line(format!("SEAT refused reason={}", error.key()));
            return clue_error_response(error.status(), error.to_string());
        };
        selected.push(note);
    }

    let primary = selected[0];
    let merged_id = primary.id.clone();
    let custom_name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let merged_name = match custom_name {
        Some(name) => truncate_chars(name, MAXIMUM_NAME_CHARACTERS),
        None => {
            let mut names: Vec<&str> = Vec::new();
            for note in &selected {
                let candidate = note.name.trim();
                if !candidate.is_empty()
                    && !names
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(candidate))
                {
                    names.push(candidate);
                }
            }
            let joined = if names.is_empty() {
                "Combined clue".to_owned()
            } else {
                names.join(" + ")
            };
            truncate_chars(&joined, MAXIMUM_NAME_CHARACTERS)
        }
    };

    let custom_detail = req
        .detail
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let merged_detail = match custom_detail {
        Some(detail) => truncate_chars(detail, MAXIMUM_CAPTION_CHARACTERS),
        None => {
            let combine_policy = df_roleplay_script::JournalPolicyOutput {
                max_clue_chars: MAXIMUM_CAPTION_CHARACTERS,
                ..df_roleplay_script::JournalPolicyOutput::default()
            };
            let mut merged = String::new();
            for note in &selected {
                merged = crate::seat::live_state::merge_clue_detail_with_policy(
                    &merged,
                    &note.detail,
                    &combine_policy,
                );
            }
            merged
        }
    };

    let worked_out = selected.iter().all(|note| note.worked_out);
    let mut combined_pictures: Vec<String> = Vec::new();
    for note in &selected {
        for pic in note.all_pictures() {
            if !combined_pictures.iter().any(|existing| existing == pic)
                && combined_pictures.len() <= MAXIMUM_CLUE_PICTURES
            {
                combined_pictures.push(pic.to_owned());
            }
        }
    }
    let picture = combined_pictures.first().cloned();
    let pictures: Vec<String> = combined_pictures
        .into_iter()
        .skip(1)
        .take(MAXIMUM_CLUE_PICTURES)
        .collect();

    let merged_note = ClueNote {
        id: merged_id.clone(),
        name: merged_name,
        detail: merged_detail,
        worked_out,
        picture,
        pictures,
    };

    let absorbed: Vec<String> = unique_ids
        .iter()
        .filter(|id| *id != &merged_id)
        .cloned()
        .collect();
    clues_state.record_absorbed(absorbed);

    let mut updated_notes: Vec<ClueNote> = notes
        .into_iter()
        .filter(|note| !unique_ids.iter().any(|id| id == &note.id))
        .collect();
    // Place the consolidated clue at the newest end of the board so it is immediately visible.
    updated_notes.push(merged_note.clone());

    let shown_was_merged = shown
        .as_deref()
        .is_some_and(|shown_id| unique_ids.iter().any(|id| id == shown_id));
    let shown_update = shown_was_merged.then(|| SceneChange::ShowClue {
        clue: merged_id.clone(),
    });
    let merged_count = unique_ids.len();
    let total = match commit_clue_board(&state, updated_notes, clues_state, shown_update).await {
        Ok(updated) => updated.len(),
        Err((status, msg)) => return clue_error_response(status, msg),
    };
    state.record_line(format!(
        "SEAT clue combined seat={seat} clue={merged_id} count={merged_count}"
    ));
    (
        StatusCode::OK,
        axum::Json(ClueCombineReply {
            clue: merged_note,
            merged_count,
            total,
        }),
    )
        .into_response()
}

/// `POST PLAY_SEAT_CLUES_ILLUSTRATE`: starts a metered, pool-gated visual evidence render for
/// `clue_id` via `AppState::image_generator().start(...)` and attaches the stored media filename
/// asynchronously without blocking the seat response (`ALPHA-125`).
async fn seat_clue_illustrate(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let seat = match clue_route_seat(&state, &headers).await {
        Ok(seat) => seat,
        Err((status, msg)) => return clue_error_response(status, msg),
    };
    let req: ClueIllustrateRequest = match read_body(body) {
        Ok(parsed) => parsed,
        Err(error) => {
            let seat_err = SeatError::from(error);
            state.record_line(format!("SEAT refused reason={}", seat_err.key()));
            return clue_error_response(seat_err.status(), seat_err.to_string());
        }
    };
    let clue_id = req.clue_id.trim().to_owned();
    let (notes, _, clues_state) = match load_live_clues_and_state(&state).await {
        Ok(loaded) => loaded,
        Err((status, msg)) => return clue_error_response(status, msg),
    };
    let Some(note) = notes.iter().find(|note| note.id == clue_id) else {
        let error = SeatError::UnknownClue { clue: clue_id };
        state.record_line(format!("SEAT refused reason={}", error.key()));
        return clue_error_response(error.status(), error.to_string());
    };
    let existing_count = note.all_pictures().len();
    if existing_count >= MAXIMUM_GENERATED_PICTURES_PER_CLUE
        || existing_count >= MAXIMUM_CLUE_PICTURES
    {
        return clue_error_response(
            StatusCode::CONFLICT,
            "This clue already has the maximum visual evidence images.",
        );
    }
    if clues_state.images_generated >= MAXIMUM_CLUE_ILLUSTRATIONS_PER_SESSION {
        return clue_error_response(
            StatusCode::CONFLICT,
            "Session visual evidence limit reached for this adventure.",
        );
    }
    let generator = state.image_generator();
    if !generator.generates() {
        return clue_error_response(
            StatusCode::CONFLICT,
            "Visual evidence image generation is not enabled on this table.",
        );
    }
    {
        let tasks = CLUE_ILLUSTRATE_TASKS.get_or_init(|| Mutex::new(Vec::new()));
        let mut guard = tasks.lock().unwrap_or_else(PoisonError::into_inner);
        guard.retain(|handle| !handle.is_finished());
        if guard.len() >= MAXIMUM_CONCURRENT_CLUE_ILLUSTRATIONS {
            return clue_error_response(
                StatusCode::TOO_MANY_REQUESTS,
                "Another visual evidence image is still developing. Try again shortly.",
            );
        }
    }

    let media_stem = clue_media_stem(&clue_id, existing_count + 1);
    let media_name = format!("{media_stem}.png");
    let prompt = build_clue_evidence_prompt(note);
    let square = Aspect::new(1, 1).ok();
    let request = match ImageRequest::new(&prompt, &media_stem, Some(Purpose::Plate), square) {
        Ok(request) => request,
        Err(error) => {
            return clue_error_response(StatusCode::BAD_REQUEST, error.to_string());
        }
    };
    let started = match generator.start(&state, request).await {
        Ok(started) => started,
        Err(error) => {
            state.record_line(format!(
                "SEAT clue illustrate_refused seat={seat} clue={clue_id} reason={}",
                error.key()
            ));
            return clue_error_response(error.status(), error.to_string());
        }
    };

    state.record_line(format!(
        "SEAT clue illustrate_started seat={seat} clue={clue_id} media={media_name}"
    ));

    let task_state = Arc::clone(&state);
    let task_clue_id = clue_id.clone();
    let handle = tokio::spawn(async move {
        match tokio::time::timeout(CLUE_ILLUSTRATE_TIMEOUT, started.finished).await {
            Ok(Ok(Ok(JobView {
                state: JobState::Stored { provenance, .. },
                ..
            }))) => {
                let media_file = provenance.media_file;
                let Ok((mut live_notes, _, mut saved_clues)) =
                    load_live_clues_and_state(&task_state).await
                else {
                    return;
                };
                saved_clues.images_generated = saved_clues.images_generated.saturating_add(1);
                if let Some(target) = live_notes.iter_mut().find(|note| note.id == task_clue_id) {
                    attach_media_to_note(target, &media_file);
                    let _ = commit_clue_board(&task_state, live_notes, saved_clues, None).await;
                    task_state.record_line(format!(
                        "SEAT clue illustrated seat={seat} clue={task_clue_id} media={media_file}"
                    ));
                } else {
                    // Clue was deleted while rendering: attach to dismissed tombstone for $0 Undo
                    // without resurrecting it on the active board.
                    let _ = saved_clues.attach_media(&task_clue_id, &media_file);
                    let writer = Arc::clone(&task_state);
                    let _ = run_blocking(
                        move || {
                            save_clues_state(&writer, &saved_clues);
                            Ok::<_, ()>(())
                        },
                        (),
                    )
                    .await;
                }
            }
            Ok(Ok(Ok(_))) => {
                task_state.record_line(format!(
                    "SEAT clue illustrate_failed seat={seat} clue={task_clue_id} reason=not_stored"
                ));
            }
            Ok(Ok(Err(error))) => {
                task_state.record_line(format!(
                    "SEAT clue illustrate_failed seat={seat} clue={task_clue_id} reason={}",
                    error.key()
                ));
            }
            Ok(Err(_)) => {
                task_state.record_line(format!(
                    "SEAT clue illustrate_failed seat={seat} clue={task_clue_id} reason=cancelled"
                ));
            }
            Err(_) => {
                task_state.record_line(format!(
                    "SEAT clue illustrate_failed seat={seat} clue={task_clue_id} reason=timeout"
                ));
            }
        }
    });
    {
        let tasks = CLUE_ILLUSTRATE_TASKS.get_or_init(|| Mutex::new(Vec::new()));
        let mut guard = tasks.lock().unwrap_or_else(PoisonError::into_inner);
        guard.retain(|existing| !existing.is_finished());
        guard.push(handle);
    }

    (
        StatusCode::OK,
        axum::Json(ClueIllustrateReply {
            clue_id,
            media: media_name,
            status: "generating".to_owned(),
        }),
    )
        .into_response()
}

/// Automatically spawns a bounded, non-blocking background visual evidence render for a newly
/// discovered clue (`#26`, `#30`) using the configured `ImageGenerator` backend (`codex-cli`),
/// sharing the same concurrency and session limits as `POST PLAY_SEAT_CLUES_ILLUSTRATE`.
/// Silently skips when image generation is disabled, the clue already has a picture, the session
/// illustration cap is reached, or concurrency is full.
pub(crate) async fn auto_illustrate_clue(state: &Arc<AppState>, note: ClueNote) {
    if !note.all_pictures().is_empty() {
        return;
    }
    let generator = state.image_generator();
    if !generator.generates() {
        return;
    }
    let reader = Arc::clone(state);
    let clues_state = run_blocking(
        move || Ok::<_, ()>(crate::seat::live_state::load_clues_state(&reader)),
        (),
    )
    .await
    .unwrap_or_default();
    if clues_state.images_generated >= MAXIMUM_CLUE_ILLUSTRATIONS_PER_SESSION {
        return;
    }
    {
        let tasks = CLUE_ILLUSTRATE_TASKS.get_or_init(|| Mutex::new(Vec::new()));
        let mut guard = tasks.lock().unwrap_or_else(PoisonError::into_inner);
        guard.retain(|handle| !handle.is_finished());
        if guard.len() >= MAXIMUM_CONCURRENT_CLUE_ILLUSTRATIONS {
            return;
        }
    }

    let clue_id = note.id.trim().to_owned();
    if clue_id.is_empty() {
        return;
    }
    let media_stem = clue_media_stem(&clue_id, 1);
    let media_name = format!("{media_stem}.png");
    let prompt = build_clue_evidence_prompt(&note);
    let square = Aspect::new(1, 1).ok();
    let Ok(request) = ImageRequest::new(&prompt, &media_stem, Some(Purpose::Plate), square) else {
        return;
    };
    let started = match generator.start(state, request).await {
        Ok(started) => started,
        Err(error) => {
            state.record_line(format!(
                "NARRATIVE clue_auto_illustrate_skipped clue={clue_id} reason={}",
                error.key()
            ));
            return;
        }
    };

    state.record_line(format!(
        "NARRATIVE clue_auto_illustrate_started clue={clue_id} media={media_name}"
    ));

    let task_state = Arc::clone(state);
    let task_clue_id = clue_id;
    let handle = tokio::spawn(async move {
        match tokio::time::timeout(CLUE_ILLUSTRATE_TIMEOUT, started.finished).await {
            Ok(Ok(Ok(JobView {
                state: JobState::Stored { provenance, .. },
                ..
            }))) => {
                let media_file = provenance.media_file;
                let Ok((mut live_notes, _, mut saved_clues)) =
                    load_live_clues_and_state(&task_state).await
                else {
                    return;
                };
                saved_clues.images_generated = saved_clues.images_generated.saturating_add(1);
                if let Some(target) = live_notes.iter_mut().find(|n| n.id == task_clue_id) {
                    attach_media_to_note(target, &media_file);
                    let _ = commit_clue_board(&task_state, live_notes, saved_clues, None).await;
                    task_state.record_line(format!(
                        "NARRATIVE clue_auto_illustrated clue={task_clue_id} media={media_file}"
                    ));
                } else {
                    let _ = saved_clues.attach_media(&task_clue_id, &media_file);
                    let writer = Arc::clone(&task_state);
                    let _ = run_blocking(
                        move || {
                            save_clues_state(&writer, &saved_clues);
                            Ok::<_, ()>(())
                        },
                        (),
                    )
                    .await;
                }
            }
            Ok(Ok(Ok(_))) => {
                task_state.record_line(format!(
                    "NARRATIVE clue_auto_illustrate_failed clue={task_clue_id} reason=not_stored"
                ));
            }
            Ok(Ok(Err(error))) => {
                task_state.record_line(format!(
                    "NARRATIVE clue_auto_illustrate_failed clue={task_clue_id} reason={}",
                    error.key()
                ));
            }
            Ok(Err(_)) => {
                task_state.record_line(format!(
                    "NARRATIVE clue_auto_illustrate_failed clue={task_clue_id} reason=cancelled"
                ));
            }
            Err(_) => {
                task_state.record_line(format!(
                    "NARRATIVE clue_auto_illustrate_failed clue={task_clue_id} reason=timeout"
                ));
            }
        }
    });
    {
        let tasks = CLUE_ILLUSTRATE_TASKS.get_or_init(|| Mutex::new(Vec::new()));
        let mut guard = tasks.lock().unwrap_or_else(PoisonError::into_inner);
        guard.retain(|existing| !existing.is_finished());
        guard.push(handle);
    }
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
#[cfg(all(test, feature = "dev-surfaces"))]
mod routes_tests;

#[cfg(test)]
mod rate_limit_tests {
    use std::collections::{HashMap, VecDeque};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use super::{RATE_LIMIT_PRUNE_THRESHOLD, check_sliding_window};

    #[test]
    fn sliding_window_blocks_over_limit_and_prunes_expired_buckets() {
        let buckets: Mutex<HashMap<u64, VecDeque<Instant>>> = Mutex::new(HashMap::new());
        let window = Duration::from_secs(60);
        for _ in 0..3 {
            assert!(check_sliding_window(&buckets, 1, window, 3).is_ok());
        }
        let retry_after = check_sliding_window(&buckets, 1, window, 3).unwrap_err();
        assert!(retry_after >= 1);

        // Seed more than RATE_LIMIT_PRUNE_THRESHOLD expired buckets and confirm pruning runs.
        let expired = Instant::now() - Duration::from_secs(120);
        {
            let mut guard = buckets.lock().unwrap();
            for key in 100..(100 + RATE_LIMIT_PRUNE_THRESHOLD as u64 + 10) {
                guard.insert(key, VecDeque::from([expired]));
            }
        }
        assert!(check_sliding_window(&buckets, 2, window, 3).is_ok());
        let guard = buckets.lock().unwrap();
        assert_eq!(guard.len(), 2);
        assert!(guard.contains_key(&1));
        assert!(guard.contains_key(&2));
    }

    #[test]
    fn host_grant_requires_matching_table_id_and_fails_closed() {
        use df_campaign::account_grant::AccountRole;

        use super::is_host_grant_authorized;

        assert!(is_host_grant_authorized(
            AccountRole::Host,
            Some("table-alpha"),
            Some("table-alpha")
        ));
        assert!(!is_host_grant_authorized(
            AccountRole::Host,
            None,
            Some("table-alpha")
        ));
        assert!(!is_host_grant_authorized(
            AccountRole::Host,
            Some("table-alpha"),
            None
        ));
        assert!(!is_host_grant_authorized(
            AccountRole::Host,
            Some("table-alpha"),
            Some("table-beta")
        ));
        assert!(!is_host_grant_authorized(
            AccountRole::Host,
            Some("   "),
            Some("   ")
        ));
        assert!(!is_host_grant_authorized(
            AccountRole::Player,
            Some("table-alpha"),
            Some("table-alpha")
        ));
    }

    #[test]
    fn verified_account_id_rejects_raw_impersonation_and_accepts_signed_grant_or_own_seat() {
        use df_campaign::account_grant::{AccountGrantClaims, AccountRole, mint};

        use crate::seat::book::VerifiedAccountId;
        use crate::seat::request::SeatError;

        const SECRET: &[u8] = b"routes-test-account-secret-0123456789";

        // Unauthenticated seat cannot pass raw account_id or empty string.
        assert_eq!(
            VerifiedAccountId::resolve(None, "victim_acct", Some(SECRET), 5_000),
            Err(SeatError::NotApplied)
        );
        assert_eq!(
            VerifiedAccountId::resolve(None, "", Some(SECRET), 5_000),
            Err(SeatError::NotApplied)
        );

        // Authenticated seat can link with empty string or matching own account_id, never another.
        assert_eq!(
            VerifiedAccountId::resolve(Some("acct_alice"), "", Some(SECRET), 5_000)
                .unwrap()
                .as_str(),
            "acct_alice"
        );
        assert_eq!(
            VerifiedAccountId::resolve(Some("acct_alice"), "acct_alice", Some(SECRET), 5_000)
                .unwrap()
                .as_str(),
            "acct_alice"
        );
        assert_eq!(
            VerifiedAccountId::resolve(Some("acct_alice"), "acct_victim", Some(SECRET), 5_000),
            Err(SeatError::NotApplied)
        );

        // Signed DFACCT1 grant upgrades an unauthenticated seat, and rejects tampered/mismatched.
        let token = mint(
            SECRET,
            &AccountGrantClaims {
                account_id: "acct_alice".to_owned(),
                display_name: "Alice".to_owned(),
                role: AccountRole::Player,
                table_id: None,
                account_balance_micro_usd: None,
                issued_at_ms: 1_000,
                expires_at_ms: 10_000,
            },
        )
        .expect("mints token");
        assert_eq!(
            VerifiedAccountId::resolve(None, &token, Some(SECRET), 5_000)
                .unwrap()
                .as_str(),
            "acct_alice"
        );
        assert_eq!(
            VerifiedAccountId::resolve(None, &token, None, 5_000),
            Err(SeatError::AccountsNotAvailable)
        );
        assert_eq!(
            VerifiedAccountId::resolve(None, &format!("{token}0"), Some(SECRET), 5_000),
            Err(SeatError::NotApplied)
        );
        assert_eq!(
            VerifiedAccountId::resolve(Some("acct_bob"), &token, Some(SECRET), 5_000),
            Err(SeatError::NotApplied)
        );
    }

    #[tokio::test]
    async fn guest_cannot_fabricate_pool_credits_when_enforced() {
        use std::sync::Arc;

        use axum::body::Bytes;
        use axum::extract::State;
        use axum::http::{HeaderMap, HeaderValue, StatusCode};

        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(crate::state::AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        state.spend().set_enforced(true);

        let raw_key = "1111111111111111111111111111111111111111111111111111111111111111";
        let mut headers = HeaderMap::new();
        headers.insert(
            df_playground::path::SEAT_KEY_HEADER,
            HeaderValue::from_static(raw_key),
        );
        let key_hash = crate::seat::key::KeyHash::from_headers(&headers).unwrap();
        {
            let mut open = state.seats().open().await.unwrap();
            open.books()
                .seat(&key_hash, 1, crate::seat::book::Holder::Guest, "Guest", 1);
            open.save(crate::seat::book::Book::Seats).await.unwrap();
        }

        let response = super::seat_pool_contribute(
            State(Arc::clone(&state)),
            headers,
            Ok(Bytes::from_static(br#"{"amount_cents":500}"#)),
        )
        .await;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(state.spend().pool_balance_micro_usd(), 0);
    }

    #[tokio::test]
    async fn seat_pool_contribute_honors_operation_id_idempotency() {
        use std::sync::Arc;

        use axum::body::Bytes;
        use axum::extract::State;
        use axum::http::{HeaderMap, HeaderValue, StatusCode};

        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(crate::state::AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        state.spend().set_enforced(true);
        state.spend().set_account_balance("seat-1", 10_000_000);

        let raw_key = "1111111111111111111111111111111111111111111111111111111111111111";
        let mut headers = HeaderMap::new();
        headers.insert(
            df_playground::path::SEAT_KEY_HEADER,
            HeaderValue::from_static(raw_key),
        );
        let key_hash = crate::seat::key::KeyHash::from_headers(&headers).unwrap();
        {
            let mut open = state.seats().open().await.unwrap();
            open.books()
                .seat(&key_hash, 1, crate::seat::book::Holder::Guest, "Guest", 1);
            open.save(crate::seat::book::Book::Seats).await.unwrap();
        }

        let payload = Bytes::from_static(br#"{"amount_cents":200,"operation_id":"op-1"}"#);
        let r1 = super::seat_pool_contribute(
            State(Arc::clone(&state)),
            headers.clone(),
            Ok(payload.clone()),
        )
        .await;
        assert_eq!(r1.status(), StatusCode::OK);
        let r2 = super::seat_pool_contribute(State(Arc::clone(&state)), headers, Ok(payload)).await;
        assert_eq!(r2.status(), StatusCode::OK);
        assert_eq!(state.spend().pool_balance_micro_usd(), 2_000_000);
        assert_eq!(state.spend().account_balance("seat-1"), Some(8_000_000));
    }

    #[tokio::test]
    async fn hero_import_enforces_per_seat_rate_limit_and_per_owner_quota() {
        use std::sync::Arc;

        use axum::body::Bytes;
        use axum::extract::State;
        use axum::http::{HeaderMap, HeaderValue, StatusCode};

        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(crate::state::AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));

        let key1 = "1111111111111111111111111111111111111111111111111111111111111111";
        let key2 = "2222222222222222222222222222222222222222222222222222222222222222";
        let mut headers1 = HeaderMap::new();
        headers1.insert(
            df_playground::path::SEAT_KEY_HEADER,
            HeaderValue::from_static(key1),
        );
        let mut headers2 = HeaderMap::new();
        headers2.insert(
            df_playground::path::SEAT_KEY_HEADER,
            HeaderValue::from_static(key2),
        );
        let hash1 = crate::seat::key::KeyHash::of(key1);
        let hash2 = crate::seat::key::KeyHash::of(key2);
        let code = {
            let mut open = state.seats().open().await.unwrap();
            open.books()
                .seat(&hash1, 1, crate::seat::book::Holder::Guest, "Alice", 1);
            open.books()
                .seat(&hash2, 2, crate::seat::book::Holder::Guest, "Bob", 1);
            let card = open
                .books()
                .add_hero(1, "Aria", "Elf", "Ranger")
                .expect("seed hero");
            let code = open.books().export_hero(&hash1, card.id).expect("export");
            open.save(crate::seat::book::Book::Seats).await.unwrap();
            open.save(crate::seat::book::Book::Heroes).await.unwrap();
            code
        };

        // Route rate limit: 10 imports allowed per minute per seat, 11th returns 429.
        let body = Bytes::from(serde_json::to_vec(&serde_json::json!({ "code": code })).unwrap());
        for _ in 0..super::MAX_HERO_IMPORTS_PER_WINDOW {
            let resp = super::hero_import(
                State(Arc::clone(&state)),
                headers1.clone(),
                Ok(body.clone()),
            )
            .await;
            assert_eq!(resp.status(), StatusCode::OK);
        }
        let limited = super::hero_import(
            State(Arc::clone(&state)),
            headers1.clone(),
            Ok(body.clone()),
        )
        .await;
        assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(
            limited
                .headers()
                .contains_key(axum::http::header::RETRY_AFTER)
        );

        // Seat 2 has its own independent rate-limit bucket.
        let seat2_resp = super::hero_import(State(Arc::clone(&state)), headers2, Ok(body)).await;
        assert_eq!(seat2_resp.status(), StatusCode::OK);

        // Per-owner hero quota: Books::add_hero and Books::import_hero cap at MAX_HEROES_PER_OWNER.
        let mut open = state.seats().open().await.unwrap();
        let existing = open.books().heroes_of(&hash1).unwrap().len();
        for idx in existing..crate::seat::book::MAX_HEROES_PER_OWNER {
            open.books()
                .add_hero(1, &format!("Hero {idx}"), "Human", "Fighter")
                .expect("under per-owner cap");
        }
        assert_eq!(
            open.books().add_hero(1, "Overflow", "Human", "Fighter"),
            Err(crate::seat::request::SeatError::HeroesFull)
        );
        assert_eq!(
            open.books().import_hero(&hash1, &code, 2),
            Err(crate::seat::request::SeatError::HeroesFull)
        );
        // Seat 2 is still well below its per-owner cap and can add heroes.
        assert!(
            open.books()
                .add_hero(2, "Bob Hero", "Dwarf", "Cleric")
                .is_ok()
        );
    }

    #[tokio::test]
    async fn host_kick_in_play_revokes_key_blocks_rejoin_and_removes_battle_seat() {
        use std::collections::BTreeMap;
        use std::sync::Arc;

        use axum::http::{HeaderMap, HeaderValue};

        use crate::seat::key::{KeyHash, SeatCaller};
        use crate::seat::request::SeatError;

        let dir = tempfile::tempdir().unwrap();
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(crate::state::AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));

        let host_key = "1111111111111111111111111111111111111111111111111111111111111111";
        let victim_key = "2222222222222222222222222222222222222222222222222222222222222222";
        let host_hash = KeyHash::of(host_key);
        let victim_hash = KeyHash::of(victim_key);
        {
            let mut open = state.seats().open().await.unwrap();
            open.books()
                .seat(&host_hash, 1, crate::seat::book::Holder::Guest, "Host", 1);
            open.books()
                .seat(&victim_hash, 2, crate::seat::book::Holder::Guest, "Bob", 2);
            let hero = open
                .books()
                .add_hero(2, "Bramble", "Halfling", "Rogue")
                .expect("hero");
            open.books()
                .choose_hero(&victim_hash, hero.id)
                .expect("choose hero");
            open.save(crate::seat::book::Book::Seats).await.unwrap();
            open.save(crate::seat::book::Book::Heroes).await.unwrap();
        }
        let mut mapping = BTreeMap::new();
        mapping.insert(1, "hero-1".to_owned());
        mapping.insert(2, "hero-2".to_owned());
        state.battle_session().set_test_active(mapping);

        let mut host_headers = HeaderMap::new();
        host_headers.insert(
            df_playground::path::SEAT_KEY_HEADER,
            HeaderValue::from_static(host_key),
        );
        let mut victim_headers = HeaderMap::new();
        victim_headers.insert(
            df_playground::path::SEAT_KEY_HEADER,
            HeaderValue::from_static(victim_key),
        );

        assert_eq!(
            SeatCaller::of(&state, &victim_headers)
                .await
                .unwrap()
                .seat(),
            2
        );
        assert_eq!(
            state
                .battle_session()
                .battle_for_seat(2)
                .unwrap()
                .actor_id
                .as_deref(),
            Some("hero-2")
        );
        let before_changes = state.change_count();

        super::revoke_kicked_seat_in_play(&state, 2)
            .await
            .expect("in-play kick revokes seat");

        // Slot and hero record remain in the story book, but the old key is rotated away.
        {
            let mut open = state.seats().open().await.unwrap();
            let slot = open.books().record_at(2).expect("slot preserved");
            assert_ne!(slot.key, victim_hash);
            assert!(slot.hero.is_some());
            assert!(open.books().seat_of(&victim_hash).is_none());
        }

        // Old key is immediately rejected by SeatCaller::of, JoinRequest::Returning, and headers.
        assert_eq!(
            SeatCaller::of(&state, &victim_headers).await.unwrap_err(),
            SeatError::UnknownKey
        );
        assert_eq!(
            super::rejoin(&state, &victim_hash).await.unwrap_err(),
            SeatError::UnknownKey
        );
        assert_eq!(state.seat_of_headers(&victim_headers).await, None);

        // Battle seat mapping was removed and change announcement fired to kill live streams.
        assert_eq!(
            state.battle_session().battle_for_seat(2).unwrap().actor_id,
            None
        );
        assert!(state.change_count() > before_changes);

        // Host seat and its battle actor remain unaffected.
        assert_eq!(
            SeatCaller::of(&state, &host_headers).await.unwrap().seat(),
            1
        );
        assert_eq!(
            state
                .battle_session()
                .battle_for_seat(1)
                .unwrap()
                .actor_id
                .as_deref(),
            Some("hero-1")
        );
    }

    #[test]
    fn caller_address_ignores_forwarded_headers_when_peer_ip_absent() {
        use std::net::SocketAddr;

        use axum::Extension;
        use axum::extract::ConnectInfo;
        use axum::http::{HeaderMap, HeaderValue};

        use super::caller_address;

        let mut spoofed = HeaderMap::new();
        spoofed.insert(
            "x-forwarded-for",
            HeaderValue::from_static("10.0.0.1, 203.0.113.44"),
        );
        spoofed.insert("x-real-ip", HeaderValue::from_static("203.0.113.55"));

        // Absent ConnectInfo must NEVER trust X-Forwarded-For or X-Real-IP.
        assert_eq!(caller_address(None, &spoofed), "loopback");

        // Non-loopback peer ignores forwarded headers and uses the actual socket peer IP.
        let direct: SocketAddr = "198.51.100.9:51234".parse().unwrap();
        assert_eq!(
            caller_address(Some(Extension(ConnectInfo(direct))), &spoofed),
            "198.51.100.9"
        );

        // Loopback reverse proxy uses the rightmost valid X-Forwarded-For address.
        let proxy: SocketAddr = "127.0.0.1:51234".parse().unwrap();
        assert_eq!(
            caller_address(Some(Extension(ConnectInfo(proxy))), &spoofed),
            "203.0.113.44"
        );
    }

    #[cfg(feature = "dev-surfaces")]
    #[tokio::test]
    async fn withheld_seat_is_rejected_on_seat_transcribe() {
        use std::sync::Arc;

        use axum::body::Bytes;
        use axum::extract::State;
        use axum::http::{HeaderMap, HeaderValue, StatusCode};
        use serde_json::Value;

        use df_playground::path::SEAT_KEY_HEADER;
        use df_playground::seat::wire::hex_digits;
        use df_table::identity::SeatId;

        use crate::engine::fence::{FenceUpdate, HoldKey};
        use crate::seat::book::{Book, Holder};
        use crate::seat::key::KeyHash;
        use crate::test_support::{STARTER_FILES, start};

        let running = start(&STARTER_FILES).await;
        let state = &running.state;
        let phone = hex_digits(&[43; 32]);
        let key_hash = KeyHash::of(&phone);
        {
            let mut open = state.seats().open().await.expect("opens books");
            open.books().seat(&key_hash, 1, Holder::Guest, "Cora", 1);
            open.save(Book::Seats).await.expect("saves seats");
        }
        let mut headers = HeaderMap::new();
        headers.insert(
            SEAT_KEY_HEADER,
            HeaderValue::from_str(&phone).expect("header"),
        );

        let engine = {
            let mut found = None;
            for _ in 0..1_000 {
                if let Ok(engine) = state.engine() {
                    found = Some(engine);
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            found.expect("dev engine runs")
        };
        let hold = HoldKey::SeatHeld {
            seat: SeatId::new(1),
        };
        engine
            .fence(FenceUpdate::Hold { hold })
            .await
            .expect("holds seat 1");

        let response = super::seat_transcribe(
            State(Arc::clone(state)),
            headers,
            Bytes::from_static(b"\0\0\0\0"),
        )
        .await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("reads body");
        let json: Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(json["error"]["cause"]["error"], "withheld", "{json}");
    }

    #[cfg(feature = "dev-surfaces")]
    #[tokio::test]
    async fn held_seat_is_blocked_before_host_choice_mutations_and_choose_hero() {
        use std::sync::Arc;

        use df_playground::seat::wire::{HostChoice, hex_digits};
        use df_table::identity::SeatId;

        use crate::engine::fence::{FenceUpdate, HoldKey};
        use crate::seat::book::{Book, Holder};
        use crate::seat::key::KeyHash;
        use crate::test_support::{STARTER_FILES, start};

        let running = start(&STARTER_FILES).await;
        let state = &running.state;
        let phone = hex_digits(&[44; 32]);
        let key_hash = KeyHash::of(&phone);
        let hero_id = {
            let mut open = state.seats().open().await.expect("opens books");
            open.books().seat(&key_hash, 1, Holder::Guest, "Host", 1);
            let hero = open
                .books()
                .add_hero(1, "Alden", "human", "fighter")
                .expect("adds hero")
                .id;
            open.save(Book::Seats).await.expect("saves seats");
            open.save(Book::Heroes).await.expect("saves heroes");
            hero
        };
        let _ = state.seats().take_host(1);

        // Place a sentinel save file to verify DeleteSave cannot delete it while seat 1 is held.
        let saves_dir = crate::seat::saves::saves_directory(state);
        std::fs::create_dir_all(&saves_dir).expect("creates saves dir");
        let sentinel = saves_dir.join("save-keep-me.json");
        std::fs::write(&sentinel, b"{}").expect("writes sentinel save");

        let engine = {
            let mut found = None;
            for _ in 0..1_000 {
                if let Ok(engine) = state.engine() {
                    found = Some(engine);
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            found.expect("dev engine runs")
        };
        let hold = HoldKey::SeatHeld {
            seat: SeatId::new(1),
        };
        engine
            .fence(FenceUpdate::Hold { hold })
            .await
            .expect("holds seat 1");

        // HostChoice::DeleteSave and HostChoice::NewAdventure must fail BEFORE mutating state.
        let del_err = super::host_choice(
            state,
            1,
            HostChoice::DeleteSave,
            Some("save-keep-me".to_owned()),
        )
        .await
        .expect_err("held host cannot delete save");
        assert_eq!(del_err.key(), "engine");
        assert!(
            sentinel.exists(),
            "held HostChoice::DeleteSave must never delete save file on disk"
        );

        let new_adv_err = super::host_choice(state, 1, HostChoice::NewAdventure, None)
            .await
            .expect_err("held host cannot trigger NewAdventure");
        assert_eq!(new_adv_err.key(), "engine");

        // choose_hero must fail BEFORE changing the seat's hero or invoking look.make_pack.
        let hero_err = super::choose_hero(state, &key_hash, hero_id)
            .await
            .expect_err("held seat cannot choose hero");
        assert_eq!(hero_err.key(), "engine");
        let mut open = state.seats().open().await.expect("opens books");
        assert_eq!(
            open.books().seat_of(&key_hash).and_then(|r| r.hero),
            None,
            "held choose_hero must not mutate seat hero binding"
        );
        drop(open);

        // Route-level L-3 test: replaying seat_pool_contribute with mismatched amount returns 409.
        engine
            .fence(FenceUpdate::Clear { hold })
            .await
            .expect("clears hold");
        state.spend().set_account_balance("seat-1", 10_000_000);
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            df_playground::path::SEAT_KEY_HEADER,
            axum::http::HeaderValue::from_str(&phone).expect("header"),
        );
        let first = super::seat_pool_contribute(
            axum::extract::State(Arc::clone(state)),
            headers.clone(),
            Ok(axum::body::Bytes::from_static(
                br#"{"amount_cents":200,"operation_id":"op-route-1"}"#,
            )),
        )
        .await;
        assert_eq!(first.status(), axum::http::StatusCode::OK);
        let conflict = super::seat_pool_contribute(
            axum::extract::State(Arc::clone(state)),
            headers,
            Ok(axum::body::Bytes::from_static(
                br#"{"amount_cents":400,"operation_id":"op-route-1"}"#,
            )),
        )
        .await;
        assert_eq!(conflict.status(), axum::http::StatusCode::CONFLICT);
    }

    #[cfg(feature = "dev-surfaces")]
    #[tokio::test]
    async fn account_grant_seeds_balance_auto_funds_host_pool_and_respects_fincen_cap() {
        use std::sync::Arc;

        use axum::body::Bytes;
        use axum::extract::State;
        use axum::http::{HeaderMap, HeaderValue, StatusCode};
        use df_campaign::account_grant::{AccountGrantClaims, AccountRole, mint};
        use df_playground::path::{LINK_HEADER, SEAT_KEY_HEADER};
        use df_playground::seat::wire::{JoinRequest, hex_digits};
        use df_table::ports::Clock as _;
        use serde_json::Value;

        use crate::observe::WallClock;
        use crate::test_support::{STARTER_FILES, start};

        const SECRET: &[u8] = b"alpha-008-pool-funding-test-secret-01234";

        let running = start(&STARTER_FILES).await;
        let state = &running.state;
        state.set_account_secret(SECRET.to_vec());
        state.spend().set_enforced(true);

        let now = WallClock.now_ms();
        let host_grant = mint(
            SECRET,
            &AccountGrantClaims {
                account_id: "acct_alpha_host".to_owned(),
                display_name: "Alpha Dev".to_owned(),
                role: AccountRole::Host,
                table_id: None,
                account_balance_micro_usd: Some(10_000_000),
                issued_at_ms: now.saturating_sub(1_000),
                expires_at_ms: now + 60_000,
            },
        )
        .expect("mints host grant");

        let phone = hex_digits(&[0x55; 32]);
        let mut headers = HeaderMap::new();
        headers.insert(SEAT_KEY_HEADER, HeaderValue::from_str(&phone).unwrap());
        headers.insert(LINK_HEADER, HeaderValue::from_str(&host_grant).unwrap());

        let join_body = serde_json::to_vec(&JoinRequest::Account {
            code: state.seats().room_code(),
            token: Some(host_grant.clone()),
        })
        .unwrap();
        let join_resp = super::join(
            State(Arc::clone(state)),
            None,
            headers.clone(),
            Ok(Bytes::from(join_body.clone())),
        )
        .await;
        assert_eq!(join_resp.status(), StatusCode::OK);
        // Host auto-funds $2.00 (2_000_000 micro-USD) into pool, leaving $8.00 in account.
        assert_eq!(state.spend().pool_balance_micro_usd(), 2_000_000);
        assert_eq!(
            state.spend().account_balance("acct_alpha_host"),
            Some(8_000_000)
        );

        // Subsequent "Add $5 to session pool" (500 cents) -> 200 OK (pool $7.00, account $3.00).
        let add5 = super::seat_pool_contribute(
            State(Arc::clone(state)),
            headers.clone(),
            Ok(Bytes::from_static(br#"{"amount_cents":500}"#)),
        )
        .await;
        assert_eq!(add5.status(), StatusCode::OK);
        assert_eq!(state.spend().pool_balance_micro_usd(), 7_000_000);
        assert_eq!(
            state.spend().account_balance("acct_alpha_host"),
            Some(3_000_000)
        );

        // Trying to add another $5 with only $3.00 left returns 409 with a clear credit message.
        let over = super::seat_pool_contribute(
            State(Arc::clone(state)),
            headers.clone(),
            Ok(Bytes::from_static(br#"{"amount_cents":500}"#)),
        )
        .await;
        assert_eq!(over.status(), StatusCode::CONFLICT);
        let over_bytes = axum::body::to_bytes(over.into_body(), usize::MAX)
            .await
            .unwrap();
        let over_json: Value = serde_json::from_slice(&over_bytes).unwrap();
        assert_eq!(
            over_json["message"],
            "Insufficient account credit ($3.00 available) — add credit on your dashboard.",
            "{over_json}"
        );

        // Re-joining with the same grant preserves the debited $3.00 balance (no double-fund).
        let rejoin_resp = super::join(
            State(Arc::clone(state)),
            None,
            headers,
            Ok(Bytes::from(join_body)),
        )
        .await;
        assert_eq!(rejoin_resp.status(), StatusCode::OK);
        assert_eq!(state.spend().pool_balance_micro_usd(), 7_000_000);
        assert_eq!(
            state.spend().account_balance("acct_alpha_host"),
            Some(3_000_000)
        );

        // FinCEN closed-loop cap check: a grant claiming > $500 ($9,999) is strictly clamped to
        // MAX_SESSION_POOL_MICRO_USD ($500.00, strictly below $2,000 FinCEN ceiling).
        let cap_run = start(&STARTER_FILES).await;
        let cap_state = &cap_run.state;
        cap_state.set_account_secret(SECRET.to_vec());
        cap_state.spend().set_enforced(true);
        let whale_grant = mint(
            SECRET,
            &AccountGrantClaims {
                account_id: "acct_whale".to_owned(),
                display_name: "Whale".to_owned(),
                role: AccountRole::Host,
                table_id: None,
                account_balance_micro_usd: Some(9_999_000_000),
                issued_at_ms: now.saturating_sub(1_000),
                expires_at_ms: now + 60_000,
            },
        )
        .expect("mints whale grant");
        let whale_phone = hex_digits(&[0x66; 32]);
        let mut whale_headers = HeaderMap::new();
        whale_headers.insert(
            SEAT_KEY_HEADER,
            HeaderValue::from_str(&whale_phone).unwrap(),
        );
        whale_headers.insert(LINK_HEADER, HeaderValue::from_str(&whale_grant).unwrap());
        let whale_body = serde_json::to_vec(&JoinRequest::Account {
            code: cap_state.seats().room_code(),
            token: Some(whale_grant),
        })
        .unwrap();
        let whale_resp = super::join(
            State(Arc::clone(cap_state)),
            None,
            whale_headers,
            Ok(Bytes::from(whale_body)),
        )
        .await;
        assert_eq!(whale_resp.status(), StatusCode::OK);
        assert_eq!(cap_state.spend().pool_balance_micro_usd(), 2_000_000);
        assert_eq!(
            cap_state.spend().account_balance("acct_whale"),
            Some(crate::spend::MAX_SESSION_POOL_MICRO_USD - 2_000_000)
        );
    }

    #[cfg(feature = "dev-surfaces")]
    #[tokio::test]
    async fn lobby_start_is_declined_fail_closed_when_imagegen_is_required_and_off() {
        use df_playground::seat::wire::{LobbyStep, SeatIntentReply, hex_digits};

        use crate::seat::book::{Book, Holder};
        use crate::seat::key::KeyHash;
        use crate::test_support::{STARTER_FILES, start};

        let running = start(&STARTER_FILES).await;
        let state = &running.state;
        state.set_require_imagegen(true);
        let phone = hex_digits(&[0x77; 32]);
        let key_hash = KeyHash::of(&phone);
        {
            let mut open = state.seats().open().await.expect("opens books");
            open.books().seat(&key_hash, 1, Holder::Guest, "Host", 1);
            open.save(Book::Seats).await.expect("saves seats");
        }
        let _ = state.seats().take_host(1);

        let reply = super::lobby_step(state, &key_hash, 1, 1, LobbyStep::Start)
            .await
            .expect("declined reply, not server error");
        assert_eq!(
            reply,
            SeatIntentReply::Declined {
                reason: crate::imagegen::IMAGEGEN_UNAVAILABLE_MESSAGE.to_owned(),
            }
        );
    }

    #[tokio::test]
    async fn standalone_host_pause_save_succeeds_without_scenario_in_lobby_and_in_play() {
        use std::sync::Arc;

        use df_playground::seat::wire::{HostChoice, hex_digits};

        use crate::seat::book::{Book, Holder};
        use crate::seat::key::KeyHash;

        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        let pkg = dir.path().join("pkg");
        std::fs::create_dir_all(&assets).unwrap();
        std::fs::create_dir_all(&pkg).unwrap();
        let files = crate::playground::PlaygroundFiles::new(assets, pkg);
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(crate::state::AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        crate::engine::routes::start_standalone_engine(&state).expect("starts standalone engine");

        let phone = hex_digits(&[0x88; 32]);
        let key_hash = KeyHash::of(&phone);
        {
            let mut open = state.seats().open().await.expect("opens books");
            open.books().seat(&key_hash, 1, Holder::Guest, "Host", 1);
            let hero = open
                .books()
                .add_hero(1, "Bram", "Human", "Fighter")
                .expect("adds hero");
            open.books()
                .choose_hero(&key_hash, hero.id)
                .expect("chooses hero");
            open.save(Book::Seats).await.expect("saves seats");
            open.save(Book::Heroes).await.expect("saves heroes");
        }
        let _ = state.seats().take_host(1);
        assert!(state.seats().scenario().is_none());

        // 1. Lobby pause & save succeeds (200 OK) with a clear table notice instead of 409.
        let lobby_choice = super::host_choice(&state, 1, HostChoice::PauseSave, None)
            .await
            .expect("standalone lobby PauseSave succeeds");
        assert_eq!(lobby_choice, HostChoice::PauseSave);
        assert!(
            state
                .seats()
                .talk()
                .notice_of(1)
                .is_some_and(|n| n.contains("saved")),
            "expected saved notice"
        );

        // 2. Move into active play (simulating standalone Start without a bash Scenario).
        let engine = state.engine().expect("engine runs");
        crate::seat::table::sit_down(engine, 1)
            .await
            .expect("seat 1 joins lobby");
        let _ = crate::seat::table::act(engine, 1, df_table::lobby::LobbyAction::Ready)
            .await
            .expect("seat 1 readies");
        let _ = crate::seat::table::act(engine, 1, df_table::lobby::LobbyAction::Start)
            .await
            .expect("seat 1 starts");
        {
            let mut open = state.seats().open().await.expect("opens books");
            open.books()
                .bind_persona(1, Some("hero-1"))
                .expect("binds persona");
            open.save(Book::Seats).await.expect("saves seats");
        }
        assert!(!crate::seat::lobby::gathering(&state).await);

        // In-play PauseSave stops the session, unbinds persona, posts notice, and returns to lobby.
        let play_choice = super::host_choice(&state, 1, HostChoice::PauseSave, None)
            .await
            .expect("standalone in-play PauseSave succeeds");
        assert_eq!(play_choice, HostChoice::PauseSave);
        assert!(
            crate::seat::lobby::gathering(&state).await,
            "in-play PauseSave must return standalone table to lobby"
        );
        assert_eq!(
            state
                .seats()
                .open()
                .await
                .unwrap()
                .books()
                .record_at(1)
                .and_then(|r| r.persona.clone()),
            None,
            "persona binding cleared on pause"
        );
        assert!(
            state
                .seats()
                .talk()
                .notice_of(1)
                .is_some_and(|n| n.contains("paused and saved")),
            "expected paused and saved notice"
        );
    }

    #[tokio::test]
    async fn host_battle_routes_enforce_host_seat_and_finish_active_battle() {
        use std::collections::BTreeMap;
        use std::sync::Arc;

        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::{TcpListener, TcpStream};

        use crate::seat::book::Book;
        use crate::seat::key::KeyHash;
        use crate::state::AppState;

        async fn post_route(addr: std::net::SocketAddr, uri: &str, seat_key: &str) -> u16 {
            let mut stream = TcpStream::connect(addr).await.expect("connect");
            let req = format!(
                "POST {uri} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
                 {}: {seat_key}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}",
                df_playground::path::SEAT_KEY_HEADER
            );
            stream.write_all(req.as_bytes()).await.expect("write");
            let mut raw = Vec::new();
            stream.read_to_end(&mut raw).await.expect("read");
            let text = String::from_utf8_lossy(&raw);
            text.lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|code| code.parse::<u16>().ok())
                .expect("status code")
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let files = crate::playground::PlaygroundFiles::new(
            dir.path().join("assets"),
            dir.path().join("pkg"),
        );
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
                df_table::testkit::MARKER_KIND,
            ])),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        let host_key = "1111111111111111111111111111111111111111111111111111111111111111";
        let guest_key = "2222222222222222222222222222222222222222222222222222222222222222";
        {
            let mut open = state.seats().open().await.expect("opens books");
            open.books().seat(
                &KeyHash::of(host_key),
                1,
                crate::seat::book::Holder::Guest,
                "Host",
                1,
            );
            open.books().seat(
                &KeyHash::of(guest_key),
                2,
                crate::seat::book::Holder::Guest,
                "Guest",
                2,
            );
            open.save(Book::Seats).await.expect("saves seats");
        }
        let _ = state.seats().take_host(1);

        let router = super::player_router(Arc::clone(&state));
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        // Non-host seat is refused on both launch and finish routes.
        for uri in [
            df_playground::path::PLAY_SEAT_HOST_BATTLE,
            df_playground::path::PLAY_SEAT_HOST_BATTLE_FINISH,
        ] {
            let status = post_route(addr, uri, guest_key).await;
            assert_eq!(status, 403, "non-host must be forbidden on {uri}");
        }

        // Host seat can cleanly finish an active battle via POST /play/seat/host/battle/finish.
        state.battle_session().set_test_active_level_url(
            "34eb266d",
            crate::battle_session::DEFAULT_BATTLE_URL.to_owned(),
            BTreeMap::from([(1, "hero-1".to_owned())]),
        );
        assert!(state.battle_session().status().active);
        let status = post_route(
            addr,
            df_playground::path::PLAY_SEAT_HOST_BATTLE_FINISH,
            host_key,
        )
        .await;
        assert_eq!(status, 200);
        assert!(
            !state.battle_session().status().active,
            "host finish route must clear active battle"
        );

        server.abort();
    }

    #[tokio::test]
    async fn seat_roll_initiative_authenticates_non_host_launches_battle_and_guards_duplicates() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use axum::Json;
        use axum::routing::{get, post};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::{TcpListener, TcpStream};

        use crate::seat::book::Book;
        use crate::seat::key::KeyHash;
        use crate::seat::table;
        use crate::state::AppState;
        use df_table::lobby::LobbyAction;

        async fn send_post(addr: std::net::SocketAddr, header_line: &str) -> (u16, String) {
            let mut stream = TcpStream::connect(addr).await.expect("connect");
            let uri = super::path::PLAY_SEAT_BATTLE_INITIATIVE;
            let req = format!(
                "POST {uri} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
                 {header_line}Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}"
            );
            stream.write_all(req.as_bytes()).await.expect("write");
            let mut raw = Vec::new();
            stream.read_to_end(&mut raw).await.expect("read");
            let text = String::from_utf8_lossy(&raw).into_owned();
            let status = text
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|code| code.parse::<u16>().ok())
                .expect("status code");
            let body = text
                .split_once("\r\n\r\n")
                .map(|(_, b)| b.to_owned())
                .unwrap_or_default();
            (status, body)
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let assets = dir.path().join("assets");
        let fixtures = assets.join("fixtures");
        std::fs::create_dir_all(&fixtures).expect("fixtures dir");
        std::fs::write(
            fixtures.join("table.json"),
            concat!(
                r#"{"name":"T","tv":{"place":"P","status":{"kind":"ok"},"elements":[]},"#,
                r#""phone":{"hero":"H","status":{"kind":"ok"}}}"#,
            ),
        )
        .expect("write fixture");
        let files = crate::playground::PlaygroundFiles::new(assets, dir.path().join("pkg"));
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
                df_table::testkit::MARKER_KIND,
            ])),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        crate::playground::reconcile_fixtures(&state).expect("reconcile fixtures");
        crate::engine::routes::start_standalone_engine(&state).expect("start standalone engine");

        let host_key = "1111111111111111111111111111111111111111111111111111111111111111";
        let guest_key = "2222222222222222222222222222222222222222222222222222222222222222";
        let unknown_key = "9999999999999999999999999999999999999999999999999999999999999999";
        let now = super::now_ms();
        {
            let mut open = state.seats().open().await.expect("opens books");
            open.books().seat(
                &KeyHash::of(host_key),
                1,
                crate::seat::book::Holder::Guest,
                "Aldric",
                now,
            );
            open.books().seat(
                &KeyHash::of(guest_key),
                2,
                crate::seat::book::Holder::Guest,
                "Lyra",
                now,
            );
            open.save(Book::Seats).await.expect("saves seats");
        }
        let _ = state.seats().take_host(1);
        let engine = state.engine().expect("engine");
        table::sit_down(engine, 1).await.expect("seat 1 joins");
        table::sit_down(engine, 2).await.expect("seat 2 joins");

        // Mock df-battle server counting launches.
        let launch_count = Arc::new(AtomicUsize::new(0));
        let counter_for_route = Arc::clone(&launch_count);
        let mock_battle = axum::Router::new()
            .route(
                "/battle/levels.json",
                get(|| async { Json(serde_json::json!({ "levels": [{ "id": "34eb266d" }] })) }),
            )
            .route(
                "/battle/launch/34eb266d",
                post(move || {
                    let count = Arc::clone(&counter_for_route);
                    async move {
                        count.fetch_add(1, Ordering::SeqCst);
                        Json(serde_json::json!({ "ok": true }))
                    }
                }),
            )
            .route(
                "/battle/state/34eb266d",
                get(|| async {
                    Json(serde_json::json!({
                        "round": 1,
                        "phase": "active",
                        "winner": null,
                        "combatants": [{
                            "id": "hero-2",
                            "name": "Lyra",
                            "side": "heroes",
                            "hit_points": 20,
                            "maximum": 20
                        }]
                    }))
                }),
            );
        let battle_listener = TcpListener::bind("127.0.0.1:0").await.expect("battle bind");
        let battle_addr = battle_listener.local_addr().expect("battle addr");
        let battle_server = tokio::spawn(async move {
            let _ = axum::serve(battle_listener, mock_battle).await;
        });
        state
            .battle_session()
            .set_test_upstream_url(format!("http://{battle_addr}"));

        let router = super::player_router(Arc::clone(&state));
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        // 1. Missing or unknown seat key is refused with 401 Unauthorized.
        let (status, _) = send_post(addr, "").await;
        assert_eq!(status, 401, "missing seat key must be 401");
        let unknown_hdr = format!(
            "{}: {unknown_key}\r\n",
            df_playground::path::SEAT_KEY_HEADER
        );
        let (status, _) = send_post(addr, &unknown_hdr).await;
        assert_eq!(status, 401, "unseated caller must be 401");

        // 2. While still gathering in the lobby, rolling initiative is refused with 409 Conflict.
        let guest_hdr = format!("{}: {guest_key}\r\n", df_playground::path::SEAT_KEY_HEADER);
        let (status, _) = send_post(addr, &guest_hdr).await;
        assert_eq!(status, 409, "lobby gathering must return 409");
        assert_eq!(launch_count.load(Ordering::SeqCst), 0);

        // 3. Transition the table into live play; non-host Seat 2 launches battle cleanly.
        assert_eq!(
            table::act(engine, 1, LobbyAction::Ready)
                .await
                .expect("seat 1 ready"),
            table::ActionResult::Applied
        );
        assert_eq!(
            table::act(engine, 2, LobbyAction::Ready)
                .await
                .expect("seat 2 ready"),
            table::ActionResult::Applied
        );
        let start_outcome = match table::act(engine, 1, LobbyAction::Start).await {
            Err(crate::seat::request::SeatError::Engine {
                cause: crate::engine::report::EngineError::TooFast { retry_after_ms },
            }) => {
                tokio::time::sleep(std::time::Duration::from_millis(
                    retry_after_ms.unwrap_or(1_000).saturating_add(50),
                ))
                .await;
                table::act(engine, 1, LobbyAction::Start)
                    .await
                    .expect("start game after pace window")
            }
            other => other.expect("start game"),
        };
        assert_eq!(start_outcome, table::ActionResult::Applied);
        assert!(
            !crate::seat::lobby::gathering(&state).await,
            "table must be in live play after LobbyAction::Start"
        );

        let (status, body) = send_post(addr, &guest_hdr).await;
        assert_eq!(
            status, 200,
            "non-host live play must launch 3D battle: {body}"
        );
        assert_eq!(launch_count.load(Ordering::SeqCst), 1);
        assert!(state.battle_session().status().active);
        let heard = state.seats().talk().snapshot_heard();
        assert!(
            heard.iter().any(|line| {
                line.text.contains("Lyra rolls Initiative") && line.text.contains("combat erupts")
            }),
            "expected initiative transcript beat, got: {heard:?}"
        );

        // 4. Duplicate launch while battle is active returns 409 Conflict without relaunching.
        let (dup_status, _) = send_post(addr, &guest_hdr).await;
        assert_eq!(dup_status, 409, "duplicate launch must return 409 Conflict");
        assert_eq!(
            launch_count.load(Ordering::SeqCst),
            1,
            "duplicate launch must not invoke df-battle a second time"
        );

        // 5. After finishing, cookie-based authentication (`df_seat_key`) also works cleanly.
        let _ = crate::battle_session::finish_battle(&state, None).await;
        let cookie_hdr = format!("Cookie: {}={guest_key}\r\n", crate::state::SEAT_KEY_COOKIE);
        let (cookie_status, cookie_body) = send_post(addr, &cookie_hdr).await;
        assert_eq!(
            cookie_status, 200,
            "cookie-authenticated non-host must launch battle: {cookie_body}"
        );
        assert_eq!(launch_count.load(Ordering::SeqCst), 2);

        let _ = crate::battle_session::finish_battle(&state, None).await;
        server.abort();
        battle_server.abort();
    }

    #[tokio::test]
    async fn visual_mode_route_enforces_host_seat_and_syncs_tv_storyboard_live() {
        use std::sync::Arc;

        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::{TcpListener, TcpStream};

        use crate::seat::book::Book;
        use crate::seat::key::KeyHash;
        use crate::state::AppState;
        use df_playground::overlay::Edit;
        use df_playground::scene::{StoryboardInset, VisualDisplayMode};
        use df_playground::seat::wire::PLAY_SEAT_VISUAL_MODE;

        async fn post_json(
            addr: std::net::SocketAddr,
            uri: &str,
            seat_key: &str,
            body: &str,
        ) -> (u16, String) {
            let mut stream = TcpStream::connect(addr).await.expect("connect");
            let req = format!(
                "POST {uri} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
                 {}: {seat_key}\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                df_playground::path::SEAT_KEY_HEADER,
                body.len()
            );
            stream.write_all(req.as_bytes()).await.expect("write");
            let mut raw = Vec::new();
            stream.read_to_end(&mut raw).await.expect("read");
            let text = String::from_utf8_lossy(&raw).into_owned();
            let status = text
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|code| code.parse::<u16>().ok())
                .expect("status code");
            (status, text)
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let assets = dir.path().join("assets");
        std::fs::create_dir_all(assets.join("fixtures")).expect("fixtures dir");
        std::fs::write(
            assets.join("fixtures").join("painters_day.json"),
            r#"{
                "name": "Lobby",
                "description": "Test fixture",
                "tv": {
                    "place": "",
                    "status": {"kind": "ok"},
                    "caption": null,
                    "backdrop": null,
                    "card": null,
                    "pills": {"logo": "inline"},
                    "party": [],
                    "seats": null,
                    "roleplay": {"title": null, "bubbles": [], "caption": null},
                    "elements": []
                },
                "phone": {
                    "hero": "The painter",
                    "goal": null,
                    "status": {"kind": "ok"},
                    "narration": [],
                    "suggested": [],
                    "groups": [],
                    "unavailable": [],
                    "note": null,
                    "image": null
                }
            }"#,
        )
        .expect("writes fixture");
        std::fs::create_dir_all(assets.join("media")).expect("media dir");
        std::fs::write(
            assets.join("media").join("inset-demo.png"),
            b"\x89PNG\r\n\x1a\ndemo",
        )
        .expect("writes inset media");
        std::fs::create_dir_all(dir.path().join("pkg")).expect("pkg dir");
        let files = crate::playground::PlaygroundFiles::new(assets, dir.path().join("pkg"));
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
                df_table::testkit::MARKER_KIND,
            ])),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        let host_key = "3333333333333333333333333333333333333333333333333333333333333333";
        let guest_key = "4444444444444444444444444444444444444444444444444444444444444444";
        {
            let mut open = state.seats().open().await.expect("opens books");
            open.books().seat(
                &KeyHash::of(host_key),
                1,
                crate::seat::book::Holder::Guest,
                "Host",
                10,
            );
            open.books().seat(
                &KeyHash::of(guest_key),
                2,
                crate::seat::book::Holder::Guest,
                "Guest",
                11,
            );
            open.books().set_host_seat(Some(1));
            open.save(Book::Seats).await.expect("saves seats");
        }
        let _ = state.seats().take_host(1);
        crate::playground::go_fixture(&state, "painters_day")
            .await
            .expect("shows fixture");
        state.narrative().push_storyboard_inset(StoryboardInset {
            id: 1,
            media: "inset-demo.png".to_owned(),
            caption: Some("Lantern flare".to_owned()),
            speaker: Some("Bram".to_owned()),
            shot: Some("tight_dramatic".to_owned()),
        });

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let app = super::player_router(Arc::clone(&state));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        // Default is FullFrame.
        assert_eq!(
            state.narrative().visual_mode(),
            VisualDisplayMode::FullFrame
        );

        // Non-host seat is refused with 403 not_host.
        let (guest_status, guest_raw) = post_json(
            addr,
            PLAY_SEAT_VISUAL_MODE,
            guest_key,
            r#"{"mode":"collage_pip"}"#,
        )
        .await;
        assert_eq!(guest_status, 403, "guest must be refused: {guest_raw}");
        assert_eq!(
            state.narrative().visual_mode(),
            VisualDisplayMode::FullFrame
        );

        // Host switches to CollagePip -> TV immediately receives Storyboard with kept inset.
        let (pip_status, pip_raw) = post_json(
            addr,
            PLAY_SEAT_VISUAL_MODE,
            host_key,
            r#"{"mode":"collage_pip"}"#,
        )
        .await;
        assert_eq!(pip_status, 200, "host switch to collage_pip: {pip_raw}");
        assert_eq!(
            state.narrative().visual_mode(),
            VisualDisplayMode::CollagePip
        );
        let Edit::Set(board) = state.playground().snapshot().scene.storyboard else {
            panic!("switching to collage_pip must push SceneChange::Storyboard");
        };
        assert_eq!(board.mode, VisualDisplayMode::CollagePip);
        assert_eq!(board.insets.len(), 1);
        assert_eq!(board.insets[0].media, "inset-demo.png");

        // Host switches to CollageStrip -> TV immediately receives CollageStrip.
        let (strip_status, strip_raw) = post_json(
            addr,
            PLAY_SEAT_VISUAL_MODE,
            host_key,
            r#"{"mode":"collage_strip"}"#,
        )
        .await;
        assert_eq!(
            strip_status, 200,
            "host switch to collage_strip: {strip_raw}"
        );
        let Edit::Set(strip_board) = state.playground().snapshot().scene.storyboard else {
            panic!("switching to collage_strip must push SceneChange::Storyboard");
        };
        assert_eq!(strip_board.mode, VisualDisplayMode::CollageStrip);
        assert_eq!(strip_board.insets.len(), 1);

        // Host switches back to FullFrame -> TV immediately hides active beat insets.
        let (full_status, full_raw) = post_json(
            addr,
            PLAY_SEAT_VISUAL_MODE,
            host_key,
            r#"{"mode":"full_frame"}"#,
        )
        .await;
        assert_eq!(full_status, 200, "host switch to full_frame: {full_raw}");
        let Edit::Set(full_board) = state.playground().snapshot().scene.storyboard else {
            panic!("switching back to full_frame must push SceneChange::Storyboard");
        };
        assert_eq!(full_board.mode, VisualDisplayMode::FullFrame);
        assert!(
            full_board.insets.is_empty(),
            "FullFrame mode must hide active beat insets cleanly"
        );

        server.abort();
    }

    #[cfg(feature = "dev-surfaces")]
    #[tokio::test]
    async fn dev_host_promote_claims_unhosted_and_force_transfers_host() {
        use std::sync::Arc;

        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::{TcpListener, TcpStream};

        use crate::seat::book::Book;
        use crate::seat::key::KeyHash;
        use crate::seat::request::{HostPromoted, SeatReply};
        use crate::state::AppState;

        async fn post_dev_json(
            addr: std::net::SocketAddr,
            uri: &str,
            body: &str,
        ) -> (u16, String) {
            let mut stream = TcpStream::connect(addr).await.expect("connect");
            let req = format!(
                "POST {uri} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(req.as_bytes()).await.expect("write");
            let mut raw = Vec::new();
            stream.read_to_end(&mut raw).await.expect("read");
            let text = String::from_utf8_lossy(&raw).into_owned();
            let status = text
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|code| code.parse::<u16>().ok())
                .expect("status code");
            let body = text
                .split_once("\r\n\r\n")
                .map_or_else(String::new, |(_, b)| b.to_owned());
            (status, body)
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let assets = dir.path().join("assets");
        std::fs::create_dir_all(&assets).expect("assets dir");
        std::fs::create_dir_all(dir.path().join("pkg")).expect("pkg dir");
        let files = crate::playground::PlaygroundFiles::new(assets, dir.path().join("pkg"));
        let log = Arc::new(crate::event_log::EventLog::default());
        let state = Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::testkit::registry_from(&[
                df_table::testkit::MARKER_KIND,
            ])),
            crate::observe::HostEventSink::new(
                Arc::clone(&log),
                Arc::new(crate::observe::WallClock),
            ),
            None,
            dir.path().to_path_buf(),
            files,
        ));
        let key1 = "1111111111111111111111111111111111111111111111111111111111111111";
        let key2 = "2222222222222222222222222222222222222222222222222222222222222222";
        {
            let mut open = state.seats().open().await.expect("opens books");
            open.books().seat(
                &KeyHash::of(key1),
                1,
                crate::seat::book::Holder::Guest,
                "Alice",
                10,
            );
            open.books().seat(
                &KeyHash::of(key2),
                2,
                crate::seat::book::Holder::Guest,
                "Bob",
                11,
            );
            open.save(Book::Seats).await.expect("saves seats");
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let app = super::dev_router(Arc::clone(&state));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        // Unknown seat is rejected with 404.
        let (unknown_status, unknown_body) =
            post_dev_json(addr, super::path::HOST, r#"{"seat":9}"#).await;
        assert_eq!(unknown_status, 404, "unknown seat: {unknown_body}");
        assert_eq!(state.seats().host_seat(), None);

        // Promote unhosted seat 1.
        let (status1, body1) = post_dev_json(addr, super::path::HOST, r#"{"seat":1}"#).await;
        assert_eq!(status1, 200, "promote seat 1: {body1}");
        let reply1: SeatReply<HostPromoted> =
            serde_json::from_str(&body1).expect("parses HostPromoted reply");
        let promoted1 = match reply1 {
            SeatReply::Done { value } => value,
            SeatReply::Rejected { error, .. } => panic!("unexpected error: {error}"),
        };
        assert_eq!(
            promoted1,
            HostPromoted {
                seat: 1,
                previous_host: None,
            }
        );
        assert_eq!(state.seats().host_seat(), Some(1));
        assert_eq!(
            state.seats().open().await.expect("open").books().host_seat(),
            Some(1)
        );

        // force=false refuses to steal host from seat 1.
        let (refused_status, refused_body) =
            post_dev_json(addr, super::path::HOST, r#"{"seat":2,"force":false}"#).await;
        assert_eq!(refused_status, 409, "force=false must refuse: {refused_body}");
        assert_eq!(state.seats().host_seat(), Some(1));

        // Default force=true force-transfers host from seat 1 to seat 2.
        let (status2, body2) = post_dev_json(addr, super::path::HOST, r#"{"seat":2}"#).await;
        assert_eq!(status2, 200, "force-transfer to seat 2: {body2}");
        let reply2: SeatReply<HostPromoted> =
            serde_json::from_str(&body2).expect("parses HostPromoted reply");
        let promoted2 = match reply2 {
            SeatReply::Done { value } => value,
            SeatReply::Rejected { error, .. } => panic!("unexpected error: {error}"),
        };
        assert_eq!(
            promoted2,
            HostPromoted {
                seat: 2,
                previous_host: Some(1),
            }
        );
        assert_eq!(state.seats().host_seat(), Some(2));
        assert_eq!(
            state.seats().open().await.expect("open").books().host_seat(),
            Some(2)
        );

        let lines = log.newest(64);
        assert!(
            lines
                .iter()
                .any(|line| line.text.contains("SEAT host promoted seat=1 source=dev")),
            "expected seat=1 promotion log in {lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.text.contains("SEAT host promoted seat=2 source=dev")),
            "expected seat=2 promotion log in {lines:?}"
        );

        server.abort();
    }

    #[tokio::test]
    async fn fifo_host_auto_promotion_picks_earliest_joined_remaining_seat() {
        use crate::seat::HostTake;
        use crate::seat::book::Book;
        use crate::seat::key::KeyHash;

        let dir = tempfile::tempdir().expect("tempdir");
        let desk = crate::seat::SeatDesk::new(dir.path().to_path_buf());
        let key1 = KeyHash::of("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        let key2 = KeyHash::of("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
        let key3 = KeyHash::of("cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc");
        {
            let mut open = desk.open().await.expect("open");
            open.books()
                .seat(&key1, 1, crate::seat::book::Holder::Guest, "Alice", 100);
            open.books()
                .seat(&key3, 3, crate::seat::book::Holder::Guest, "Cara", 150);
            open.books()
                .seat(&key2, 2, crate::seat::book::Holder::Guest, "Bob", 200);
            open.save(Book::Seats).await.expect("save");
        }
        assert_eq!(desk.claim_host(1).await.expect("claim 1"), HostTake::Claimed);

        // Removing host seat 1 promotes seat 3 (joined_ms=150) over seat 2 (joined_ms=200).
        {
            let mut open = desk.open().await.expect("open");
            open.books().free(1);
            desk.release_host(1);
            assert_eq!(desk.promote_fifo_host(open.books()), Some(3));
            assert_eq!(desk.host_seat(), Some(3));
            assert_eq!(open.books().host_seat(), Some(3));
            // Calling again while valid host 3 exists is a no-op.
            assert_eq!(desk.promote_fifo_host(open.books()), None);
            open.save(Book::Seats).await.expect("save");
        }

        // Removing host seat 3 promotes remaining solo seat 2.
        {
            let mut open = desk.open().await.expect("open");
            open.books().free(3);
            desk.release_host(3);
            assert_eq!(desk.promote_fifo_host(open.books()), Some(2));
            assert_eq!(desk.host_seat(), Some(2));
            assert_eq!(open.books().host_seat(), Some(2));
            open.save(Book::Seats).await.expect("save");
        }

        // Removing last seat clears host to None.
        {
            let mut open = desk.open().await.expect("open");
            open.books().free(2);
            desk.release_host(2);
            assert_eq!(desk.promote_fifo_host(open.books()), None);
            assert_eq!(desk.host_seat(), None);
            assert_eq!(open.books().host_seat(), None);
        }
    }
}
