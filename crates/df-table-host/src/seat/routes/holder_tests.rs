//! F1: a seat action acts for, and is answered to, the key that holds the seat when it acts and
//! when it is answered. A request let in before its seat changed hands never acts on the next
//! holder's seat, a kept answer is only its own key's, and a key that left with a Leave can still
//! be told that Leave after a hold or a lost answer.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue};
use serde_json::Value;

use df_playground::path::SEAT_KEY_HEADER;
use df_playground::seat::wire::{
    JoinStatus, LobbyStep, SeatAction, SeatIntentReply, SeatOutcome, hex_digits,
};
use df_table::identity::SeatId;

use super::{act, leave, once, seat_action, seat_guest};
use crate::engine::EngineHandle;
use crate::engine::fence::{FenceUpdate, HoldKey};
use crate::seat::key::{KeyHash, SeatCaller};
use crate::seat::request::{SeatActionError, SeatError};
use crate::seat::table;
use crate::seat::talk::Begun;
use crate::state::AppState;
use crate::test_support::{STARTER_FILES, start};

/// A phone's seat key.
fn phone(byte: u8) -> String {
    hex_digits(&[byte; 32])
}

fn headers(phone: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        SEAT_KEY_HEADER,
        HeaderValue::from_str(phone).expect("a header value"),
    );
    headers
}

/// The table's engine, once the host has installed it.
async fn engine_of(state: &AppState) -> &EngineHandle {
    for _ in 0..1_000 {
        if let Ok(engine) = state.engine() {
            return engine;
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    panic!("the dev engine never started");
}

/// Seats the guest of `phone`: the seat it got.
async fn seat(state: &AppState, phone: &str, name: &str) -> u64 {
    match seat_guest(state, &KeyHash::of(phone), name).await {
        Ok(JoinStatus::Seated { seat }) => seat.seat,
        other => panic!("not seated: {other:?}"),
    }
}

fn lobby(said: u64, step: LobbyStep) -> SeatAction {
    SeatAction::Lobby { said, step }
}

/// The status and the JSON body of `PLAY_SEAT_ACTION` answering `action` from `phone`.
async fn send(state: &Arc<AppState>, phone: &str, action: &SeatAction) -> (u16, Value) {
    let body = Bytes::from(serde_json::to_vec(action).expect("an action body"));
    let response = seat_action(State(Arc::clone(state)), headers(phone), Ok(body)).await;
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a whole body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn a_request_let_in_before_its_seat_changed_hands_never_acts_for_the_next_holder() {
    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let engine = engine_of(state).await;
    let (first, next) = (phone(7), phone(8));
    assert_eq!(seat(state, &first, "Mara").await, 1);
    // The first phone's Ready is let in, then waits (as on the presence work of `SeatCaller::of`).
    let stale = SeatCaller::of(state, &headers(&first))
        .await
        .expect("the first phone holds seat 1");
    // Meanwhile it leaves, and another phone takes the seat.
    leave(state, Some(&KeyHash::of(&first)), 1)
        .await
        .expect("left");
    assert_eq!(
        seat(state, &next, "Danny").await,
        1,
        "the seat changed hands"
    );

    let ready = lobby(5, LobbyStep::Ready);
    let (doer, done) = (Arc::clone(state), ready.clone());
    let answer = once(state, &KeyHash::of(&first), 1, ready, async move {
        act(&doer, &stale, done).await
    })
    .await;

    assert_eq!(answer, Err(SeatActionError::Seat(SeatError::UnknownKey)));
    let view = table::authoritative(engine, 1).await.expect("seat 1 reads");
    assert!(
        !table::is_ready(&view),
        "the next holder never tapped Ready"
    );
}

#[tokio::test]
async fn a_kept_answer_is_only_its_own_keys_never_the_next_holders() {
    let running = start(&STARTER_FILES).await;
    let (first, next) = (KeyHash::of(&phone(7)), KeyHash::of(&phone(8)));
    let ready = lobby(5, LobbyStep::Ready);
    let applied = SeatOutcome::Lobby {
        lobby: SeatIntentReply::Applied,
    };
    // A completion of the first holder's request lands after the seat changed hands.
    running
        .state
        .seats()
        .talk()
        .remember(1, &first, ready.clone(), applied.clone());

    let mut talk = running.state.seats().talk();
    assert_eq!(
        talk.begin(1, &next, &ready),
        Begun::Started,
        "the next holder's request is its own"
    );
    assert_eq!(
        talk.begin(1, &first, &ready),
        Begun::Before(Ok(applied)),
        "the first holder's repeat is answered from what it did"
    );
}

#[tokio::test]
async fn a_leave_whose_answer_was_lost_or_withheld_is_still_told_to_its_phone() {
    let running = start(&STARTER_FILES).await;
    let state = &running.state;
    let engine = engine_of(state).await;
    let first = phone(7);
    assert_eq!(seat(state, &first, "Mara").await, 1);
    seat(state, &phone(8), "Danny").await;
    let leave_table = lobby(11, LobbyStep::Leave);
    // Done, and its answer lost on the way: the phone sends it again with the same id.
    let (status, answer) = send(state, &first, &leave_table).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["value"]["lobby"]["outcome"], "left", "{answer}");
    let hold = HoldKey::SeatHeld {
        seat: SeatId::new(1),
    };
    engine
        .fence(FenceUpdate::Hold { hold })
        .await
        .expect("applied");

    // While the seat is held the repeat is withheld, although the book no longer seats the key.
    let (status, answer) = send(state, &first, &leave_table).await;
    assert_eq!(status, 503, "held: not told yet: {answer}");
    assert_eq!(
        answer["error"]["cause"]["error"], "applied_withheld",
        "{answer}"
    );

    engine
        .fence(FenceUpdate::Clear { hold })
        .await
        .expect("cleared");
    let (status, answer) = send(state, &first, &leave_table).await;
    assert_eq!(status, 200, "the Leave is told after the hold: {answer}");
    assert_eq!(answer["value"]["lobby"]["outcome"], "left", "{answer}");
    // Only that Leave: anything else from the key that left is `unknown_key`.
    let (status, answer) = send(state, &first, &lobby(12, LobbyStep::Ready)).await;
    assert_eq!(status, 404, "{answer}");
    assert_eq!(answer["error"]["error"], "unknown_key", "{answer}");
}
