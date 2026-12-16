//! Seat HTTP/action transport, idempotent action retry (`act` / `say`), refusal wording, and
//! machine transition helpers.

use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen_futures::spawn_local;

use super::poll::poll_once;
use super::render::{draw, follow_play};
use super::state::{
    clear_stored_account_token, seat_key, with_seat, with_seat_view, with_unsettled,
};
use crate::app::frames::{seat_link_back, seat_link_lost, wait_or_wake};
use crate::app::state::log_error;
use crate::backoff::retry_delay_ms;
use crate::dev_reply::{ErrorTag, Rejection};
use crate::net::{Call, CallError, NetError, call};
use crate::pages::wire::PagesErrorKind;
use crate::path::PLAY_SEAT_ACTION;
use crate::seat::wire::{
    SAID_TIME_SHIFT, SEAT_TROUBLE_WORDS, SayKind, SeatAction, SeatActionErrorKind, SeatErrorKind,
    SeatOutcome,
};
use crate::seat::{SeatEvent, SeatMachine, SeatState};
use crate::timeline::ErrorSource;

/// Says `line` as the seat's character, as written, to the character `to` of the shown scene when
/// one is named: the answer to what the table asks it, or talk of its own (`kind`). A suggested
/// card's line carries the thing the card is about (`thing`, its id), a typed line none. Why it
/// was not taken, when it was not (`player_words` says it to the player).
///
/// Each draft has its own `said` id. A draft sent again after an answer that never came (the same
/// words, to the same character, of the same kind and card) is sent with the same body and id, so
/// the host answers it as before and the character says it once; a new draft gets a new id.
pub async fn say(
    line: &str,
    to: Option<String>,
    kind: SayKind,
    thing: Option<String>,
) -> Result<(), CallError<SeatErrorKind>> {
    // An answer names the ask the phone shows, so one to an ask the table has replaced is refused
    // (`stale_ask`), never taken as the next ask's answer.
    let action = match kind {
        SayKind::Answer => SeatAction::Answer {
            said: 0,
            ask: with_seat_view(|view| view.ask.as_ref().map(|asked| asked.id)).flatten(),
            text: line.to_owned(),
            to,
            thing,
        },
        SayKind::Talk => SeatAction::Talk {
            said: 0,
            text: line.to_owned(),
            to,
        },
    };
    let said = act(action, None).await;
    // Refresh the seat view in the background so `asked()` clears the composer immediately once
    // `POST /play/seat/action` is acknowledged instead of leaving sent text in the input.
    spawn_local(async {
        poll_once().await;
    });
    said.map(|_| ()).map_err(seat_error)
}

/// Does `action` as this seat (`path::PLAY_SEAT_ACTION`), within `timeout_ms` when it may wait
/// on work: what it came to, or why not. The action gets a new `said` id, but an action equal to
/// one whose answer has not come gets that one's id, so the host does it once.
///
/// An action that did not reach the host, whose answer was lost on the way, or that the host is
/// still doing (`in_flight`) is sent again with the same id after the backoff's wait, or at once
/// when the link is back (`frames::wake`), until the host answers it: a tap made while the link is
/// down is never dropped, and the link line says why it waits. Done or refused (but for the
/// table's own refusal, `settles`), it is settled; an answer that cannot be read, or a request
/// that cannot be made, is returned as it is and the action stays unsettled for a tap again.
pub(in crate::app) async fn act(
    action: SeatAction,
    timeout_ms: Option<u64>,
) -> Result<SeatOutcome, CallError<SeatActionErrorKind>> {
    let action = with_unsettled(|unsettled| unsettled.take_up(&action, new_said_id()));
    let mut failures = 0_u32;
    loop {
        let request = Call::post(PLAY_SEAT_ACTION, &action);
        let request = match timeout_ms {
            Some(timeout_ms) => request.within(timeout_ms),
            None => request,
        };
        let answer = seat_call::<SeatOutcome, SeatActionErrorKind>(request).await;
        if !answer_lost(&answer) {
            if settles(&answer) {
                with_unsettled(|unsettled| unsettled.settle(action.said()));
            }
            return answer;
        }
        failures = failures.saturating_add(1);
        wait_or_wake(retry_delay_ms(failures)).await;
    }
}

/// Whether the host's answer ends the action: done, or refused for good. The table's own refusal
/// (`Engine`) does not: it is also what a held or revoked seat is answered, an action the table may
/// already have done, so the next tap of the same action is sent again with the same id and the
/// host answers it from what it did, never does it twice.
fn settles(answer: &Result<SeatOutcome, CallError<SeatActionErrorKind>>) -> bool {
    match answer {
        Ok(_) => true,
        Err(CallError::Refused(rejection)) => {
            // `store_unconfirmed`: the purchase may have landed, so the next tap of the same
            // action keeps its `said` id and the host answers it from its receipt.
            !matches!(
                rejection.kind,
                Some(SeatActionErrorKind::Seat(SeatErrorKind::Engine))
                    | Some(SeatActionErrorKind::Pages(PagesErrorKind::StoreUnconfirmed))
            )
        }
        _ => false,
    }
}

/// Whether an action's answer never came, so it is sent again: the request did not reach the
/// host, no whole answer came back, or the host is still doing it (`in_flight`).
fn answer_lost(answer: &Result<SeatOutcome, CallError<SeatActionErrorKind>>) -> bool {
    match answer {
        Err(CallError::Net(
            NetError::Unreachable { .. }
            | NetError::TimedOut { .. }
            | NetError::NotAResponse { .. }
            | NetError::Unreadable { .. },
        )) => true,
        Err(CallError::Refused(rejection)) => {
            rejection.kind == Some(SeatActionErrorKind::Seat(SeatErrorKind::InFlight))
        }
        _ => false,
    }
}

/// An action's refusal as the seat routes word it.
pub(in crate::app) fn seat_error(
    error: CallError<SeatActionErrorKind>,
) -> CallError<SeatErrorKind> {
    match error {
        CallError::Refused(rejection) => CallError::Refused(Rejection {
            kind: rejection.kind.and_then(SeatActionErrorKind::seat),
            message: rejection.message,
        }),
        CallError::Net(error) => CallError::Net(error),
        CallError::Unreadable { address, cause } => CallError::Unreadable { address, cause },
        CallError::Unwritable { address, cause } => CallError::Unwritable { address, cause },
    }
}

/// The part of an action's outcome the caller asked for, or the outcome as unreadable when the
/// host answered with another kind.
pub(in crate::app) fn outcome<T, K>(
    answer: Result<SeatOutcome, CallError<K>>,
    pick: impl FnOnce(SeatOutcome) -> Option<T>,
) -> Result<T, CallError<K>> {
    let outcome = answer?;
    let what = format!("{outcome:?}");
    pick(outcome).ok_or(CallError::Unreadable {
        address: PLAY_SEAT_ACTION.to_owned(),
        cause: format!("another outcome than asked: {what}"),
    })
}

/// A new draft's `said` id: 64 random bits, so two drafts of one seat never share one.
fn new_said_id() -> u64 {
    // The time in the high bits, so the host can tell an old action from a new one; the rest is
    // random, so two taps in one millisecond are two actions.
    let now_ms = js_sys::Date::now() as u64;
    let random =
        (u64::from(crate::app::random_bits()) << 32) | u64::from(crate::app::random_bits());
    (now_ms << SAID_TIME_SHIFT) | (random & ((1 << SAID_TIME_SHIFT) - 1))
}

/// A seat refusal that came through another route (the look studio's): the machine follows it as
/// it follows the seat routes' own, so a key the host lost goes back to "Who are you?".
pub(in crate::app) fn seat_refused(kind: SeatErrorKind) {
    apply(SeatEvent::Refused {
        kind: Some(kind),
        message: refusal_words(Some(kind)),
    });
}

/// The player's words for a refusal of kind `kind` (the host's own sentence stays in the log).
pub(in crate::app) fn refusal_words(kind: Option<SeatErrorKind>) -> String {
    kind.map_or(SEAT_TROUBLE_WORDS, SeatErrorKind::player_words)
        .to_owned()
}

/// What the player is told when a seat route gave no value: the words for the host's refusal, or
/// that it did not reach the table.
pub(in crate::app) fn player_words(error: &CallError<SeatErrorKind>) -> String {
    match error {
        CallError::Refused(rejection) => refusal_words(rejection.kind),
        CallError::Net(_) | CallError::Unreadable { .. } | CallError::Unwritable { .. } => {
            SEAT_TROUBLE_WORDS.to_owned()
        }
    }
}

/// Extracts a concise player-facing error string from a raw HTTP/network error returned by
/// JSON/text endpoints (battle initiative, battle host control, clues CRUD).
pub(super) fn battle_error_detail(error: &NetError) -> String {
    match error {
        NetError::Status { body, .. } => serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|value| {
                value
                    .get("error")
                    .or_else(|| value.get("message"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|msg| !msg.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| SEAT_TROUBLE_WORDS.to_owned()),
        NetError::TimedOut { .. } => {
            "Timed out starting the 3D battle. Check the battle server and try again.".to_owned()
        }
        _ => SEAT_TROUBLE_WORDS.to_owned(),
    }
}

/// Asks a seat route (or a look route) as this phone's seat key: the value, or why not, noted with
/// its address. An ask that did not reach the host shows the link line; any answer ends it.
pub(in crate::app) async fn seat_call<T: DeserializeOwned, K: ErrorTag>(
    request: Call<'_>,
) -> Result<T, CallError<K>> {
    let address = request.address().to_owned();
    let Some(key) = seat_key() else {
        return Err(CallError::Unwritable {
            address,
            cause: "the phone has no seat key".to_owned(),
        });
    };
    let answer = call(request.with_seat_key(&key)).await;
    match &answer {
        Ok(_) => seat_link_back(),
        Err(CallError::Net(error)) => {
            log_error(ErrorSource::Net, &error.to_string());
            seat_link_lost(error.clone());
        }
        Err(error) => {
            seat_link_back();
            log_error(ErrorSource::Net, &format!("{address}: {error}"));
        }
    }
    answer
}

/// Reads the seat route at `address`.
pub(in crate::app) async fn get<T: DeserializeOwned>(
    address: &str,
) -> Result<T, CallError<SeatErrorKind>> {
    seat_call(Call::get(address)).await
}

/// Posts `body` to the seat route at `address`.
pub(in crate::app) async fn post<Body: Serialize, T: DeserializeOwned>(
    address: &str,
    body: &Body,
) -> Result<T, CallError<SeatErrorKind>> {
    seat_call(Call::post(address, body)).await
}

/// Applies `event` to the machine and draws what changed.
pub(super) fn apply(event: SeatEvent) {
    change_machine_if(|machine| machine.apply(event));
}

/// Changes the machine and draws what changed. Entering `creation` opens the look studio; leaving
/// it lets the studio go.
pub(super) fn change_machine(change: impl FnOnce(&mut SeatMachine)) {
    change_machine_if(|machine| {
        change(machine);
        true
    });
}

fn change_machine_if(change: impl FnOnce(&mut SeatMachine) -> bool) {
    let creating = || {
        with_seat(|page| matches!(page.machine.state(), SeatState::Creation { .. }))
            .unwrap_or(false)
    };
    let was_creating = creating();
    let changed = with_seat(|page| change(&mut page.machine)).unwrap_or(false);
    if !changed {
        return;
    }
    let seated_now = with_seat(|page| {
        matches!(
            page.machine.state(),
            SeatState::Seated { .. } | SeatState::ChooseHero { .. } | SeatState::Creation { .. }
        )
    })
    .unwrap_or(false);
    if seated_now {
        clear_stored_account_token();
    }
    match (was_creating, creating()) {
        (false, true) => crate::app::look::enter(),
        (true, false) => crate::app::look::leave(),
        _ => {}
    }
    draw();
    follow_play();
}

/// Applies a value as `event`, or the refusal in the player's words. `false` when the ask failed.
pub(super) fn settle<T>(
    answer: Result<T, CallError<SeatErrorKind>>,
    event: impl FnOnce(T) -> SeatEvent,
) -> bool {
    match answer {
        Ok(value) => apply(event(value)),
        Err(CallError::Refused(rejection)) => apply(SeatEvent::Refused {
            kind: rejection.kind,
            message: refusal_words(rejection.kind),
        }),
        Err(CallError::Net(_) | CallError::Unreadable { .. } | CallError::Unwritable { .. }) => {
            return false;
        }
    }
    true
}
