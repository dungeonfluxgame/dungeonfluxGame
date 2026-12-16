//! Shared helpers for the seat routes: wall clock, seat authentication and custody fencing,
//! room-code/host-key admission, error-reply mapping, per-seat sliding-window rate limits,
//! lobby broadcasts, and checkpoint refreshing.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::net::SocketAddr;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::Extension;
use axum::body::Bytes;
use axum::extract::ConnectInfo;
use axum::extract::rejection::BytesRejection;
use axum::http::header::RETRY_AFTER;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;

use df_rules::local_journey::valid_character_name;
use df_table::ports::Clock;

use crate::dev_http::{RouteError, read_body, reply};
use crate::engine::request::AudienceSpec;
use crate::observe::WallClock;
use crate::seat::book::{Books, SeatRecord};
use crate::seat::key::{KeyHash, SeatCaller};
use crate::seat::live_state::{load_checkpoint, save_checkpoint};
use crate::seat::request::SeatError;
use crate::seat::room::Missed;
use crate::seat::table;
use crate::state::AppState;

const TRANSCRIBE_RATE_WINDOW: Duration = Duration::from_secs(60);
const MAX_TRANSCRIBES_PER_WINDOW: usize = 12;
const SEAT_ACTION_RATE_WINDOW: Duration = Duration::from_secs(60);
const MAX_SEAT_ACTIONS_PER_WINDOW: usize = 30;
const HERO_IMPORT_RATE_WINDOW: Duration = Duration::from_secs(60);
pub(super) const MAX_HERO_IMPORTS_PER_WINDOW: usize = 10;
pub(super) const RATE_LIMIT_PRUNE_THRESHOLD: usize = 64;

type SeatRateBuckets = LazyLock<Mutex<HashMap<(usize, u64), VecDeque<Instant>>>>;

/// Milliseconds since the Unix epoch now, from the host's wall clock. Read at the edge.
pub(super) fn now_ms() -> u64 {
    WallClock.now_ms()
}

pub(super) fn checked_name(name: &str) -> Result<&str, SeatError> {
    if valid_character_name(name) {
        Ok(name)
    } else {
        Err(SeatError::InvalidName)
    }
}

/// Writes `SEAT refused reason=<key>` for a refusal a phone was given, then answers.
pub(super) fn answer_phone<T: serde::Serialize>(
    state: &AppState,
    result: Result<T, SeatError>,
) -> Response {
    if let Err(error) = &result {
        state.record_line(format!("SEAT refused reason={}", error.key()));
    }
    reply(result)
}

/// Where a request came from, for counting a run of wrong room codes: the phone's address on the
/// player listener; the loopback listener says none. When behind a local reverse proxy (loopback
/// peer), respects the rightmost valid IP in `X-Forwarded-For` (falling back to `X-Real-Ip`) so
/// one mistyped room code does not lock out every player sharing the proxy. When peer address info
/// is absent, forwarded headers are untrusted and ignored.
pub(super) fn caller_address(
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
pub(super) fn admit_code(
    state: &AppState,
    step: &str,
    address: &str,
    code: &str,
) -> Result<(), SeatError> {
    admit(
        state,
        step,
        state.seats().check_code(address, code),
        ("code_mismatch", SeatError::CodeMismatch),
    )
}

/// `checked` (a try at the room code or the host key) as the route answers it: a miss is `wrong`
/// (its line reason and its error), a try inside the address's wait is `too_many_guesses`.
pub(super) fn admit(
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
pub(super) fn answer_code_route<T: serde::Serialize>(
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

/// Enforces the engine's seat custody fence (`table::withheld_gate`) when an engine is running.
pub(super) async fn check_seat_custody(state: &AppState, seat: u64) -> Result<(), SeatError> {
    if let Ok(engine) = state.engine() {
        table::withheld_gate(engine, seat, false).await?;
    }
    Ok(())
}

/// Authenticates the seated caller from `headers` and enforces the engine's seat custody fence.
pub(super) async fn authenticated_seat(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<SeatRecord, SeatError> {
    let SeatCaller { record } = SeatCaller::of(state, headers).await?;
    check_seat_custody(state, record.seat).await?;
    Ok(record)
}

/// Authenticates the seated caller, enforces seat custody, and requires that the seat is the
/// active table host (`SeatError::NotHost` otherwise).
pub(super) async fn authenticated_host_seat(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<SeatRecord, SeatError> {
    let record = authenticated_seat(state, headers).await?;
    if state.seats().host_seat() != Some(record.seat) {
        return Err(SeatError::NotHost);
    }
    Ok(record)
}

/// `answer` for `holder`'s `seat`, given only if the seat is not withheld at this moment and the
/// key still holds it, after every await that built it: a hold or a revocation that landed while
/// the answer was being made wins, for a success and for a failure alike (a failure can tell the
/// seat what the table holds), and a seat that changed hands meanwhile is `unknown_key`.
pub(super) async fn gated<T>(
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

/// That `seat` is the host, else `not_host` and one `SEAT <what> refused reason=not_host seat=`
/// line.
pub(super) fn require_host(state: &AppState, what: &str, seat: u64) -> Result<(), SeatError> {
    if state.seats().host_seat() == Some(seat) {
        return Ok(());
    }
    state.record_line(format!("SEAT {what} refused reason=not_host seat={seat}"));
    Err(SeatError::NotHost)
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

/// Authenticates a seated caller via header or session cookie and enforces seat custody, mapping
/// missing/unknown keys to `401 Unauthorized` and custody failures to `403 Forbidden`.
pub(super) async fn authenticate_seat_or_cookie(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<SeatCaller, (StatusCode, String)> {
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
    Ok(caller)
}

/// Returns a JSON `{ "error": <message> }` HTTP response with `status`.
pub(super) fn json_error_response(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        axum::Json(serde_json::json!({ "error": message.into() })),
    )
        .into_response()
}

/// Parses a JSON body or records `SEAT refused` and returns `(status, message)`.
pub(super) fn read_json_or_error<T: DeserializeOwned>(
    state: &AppState,
    body: Result<Bytes, BytesRejection>,
) -> Result<T, (StatusCode, String)> {
    read_body(body).map_err(|error| {
        let seat_err = SeatError::from(error);
        state.record_line(format!("SEAT refused reason={}", seat_err.key()));
        (seat_err.status(), seat_err.to_string())
    })
}

/// Whether the table's lobby machine is currently gathering (defaults to `true` when no engine is
/// installed and `false` when the engine view cannot be read).
pub(super) async fn is_table_gathering(state: &AppState) -> bool {
    match state.engine() {
        Ok(engine) => match engine.intent_view(AudienceSpec::Tv).await {
            Ok(view) => table::is_gathering(&view),
            Err(_) => false,
        },
        Err(_) => true,
    }
}

/// Refreshes the TV lobby overlay and wakes connected seat/TV watchers so lobby state changes
/// (Ready, Unready, Leave) appear immediately across all clients.
pub(super) async fn broadcast_lobby_update(state: &AppState) {
    crate::seat::lobby::show(state).await;
    state.announce_change();
}

/// Refreshes an existing `live-state.json` checkpoint on disk so live-session mutations
/// (visual display mode changes, clue pruning) persist atomically across restarts.
/// No-op when no checkpoint exists yet.
pub(super) fn refresh_existing_checkpoint(state: &AppState) {
    if let Some(checkpoint) = load_checkpoint(state) {
        save_checkpoint(state, &checkpoint);
    }
}

pub(crate) fn check_sliding_window<K: Eq + Hash>(
    buckets: &Mutex<HashMap<K, VecDeque<Instant>>>,
    key: K,
    window: Duration,
    max_per_window: usize,
) -> Result<(), u64> {
    let now = Instant::now();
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

pub(super) fn allow_seat_transcribe(app_id: usize, seat: u64) -> Result<(), u64> {
    static BUCKETS: SeatRateBuckets = LazyLock::new(|| Mutex::new(HashMap::new()));

    check_sliding_window(
        &BUCKETS,
        (app_id, seat),
        TRANSCRIBE_RATE_WINDOW,
        MAX_TRANSCRIBES_PER_WINDOW,
    )
}

pub(super) fn allow_seat_action(app_id: usize, seat: u64) -> Result<(), u64> {
    static BUCKETS: SeatRateBuckets = LazyLock::new(|| Mutex::new(HashMap::new()));

    check_sliding_window(
        &BUCKETS,
        (app_id, seat),
        SEAT_ACTION_RATE_WINDOW,
        MAX_SEAT_ACTIONS_PER_WINDOW,
    )
}

pub(super) fn allow_hero_import(app_id: usize, seat: u64) -> Result<(), u64> {
    static BUCKETS: SeatRateBuckets = LazyLock::new(|| Mutex::new(HashMap::new()));

    check_sliding_window(
        &BUCKETS,
        (app_id, seat),
        HERO_IMPORT_RATE_WINDOW,
        MAX_HERO_IMPORTS_PER_WINDOW,
    )
}

pub(crate) fn rate_limited_response(retry_after_s: u64) -> Response {
    let mut response = IntoResponse::into_response((
        StatusCode::TOO_MANY_REQUESTS,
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
