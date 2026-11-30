//! What the seat routes ask the table's engine: a seat's view, and a seat's lobby action
//! submitted through the wire intent's one path (`engine::routes::play::submit_intent`). The
//! seat is always the one the key gave; the lobby machine decides what happens.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use df_protocol::common as wire;
use df_table::lobby::{self, LobbyAction};

use super::key::KeyHash;
use super::request::SeatError;
use crate::engine::EngineHandle;
use crate::engine::machine_io::{WireIntentBody, WireIntentKind};
use crate::engine::report::EngineError;
use crate::engine::request::AudienceSpec;
use crate::engine::routes::play::submit_intent;

/// What the table did with one of a seat's actions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ActionResult {
    Applied,
    /// Declined, with the sentence the seat is shown.
    Declined(String),
    /// Anything else (a question back, a pending answer, an observation of the operation).
    NotApplied,
}

/// The seat's view, read without a view line of its own (the action that follows writes one).
pub(crate) async fn quiet_view(
    engine: &EngineHandle,
    seat: u64,
) -> Result<wire::MachineView, SeatError> {
    Ok(engine.intent_view(AudienceSpec::Seat { seat }).await?)
}

/// The seat's view, or `None` when the seat is withheld right now (a hold or a revocation): for
/// a path that looks at seats other than the caller's, a withheld seat is absent and never
/// stops the others being served.
pub(crate) async fn peek(
    engine: &EngineHandle,
    seat: u64,
) -> Result<Option<wire::MachineView>, SeatError> {
    match quiet_view(engine, seat).await {
        Ok(view) => Ok(Some(view)),
        Err(SeatError::Engine {
            cause: EngineError::Withheld { .. },
        }) => Ok(None),
        Err(error) => Err(error),
    }
}

/// The seat's view as the table holds it, read for a path that looks at seats other than the
/// caller's (the roster, the party a Start launches, presence): nothing is delivered, so a hold
/// or a revocation of the seat does not change what is read. The authoritative state of a held
/// seat is its real state; only its delivery is withheld.
pub(crate) async fn authoritative(
    engine: &EngineHandle,
    seat: u64,
) -> Result<wire::MachineView, SeatError> {
    Ok(engine.observed(seat).await?.view)
}

/// What a phone is answered once its action has been done and its bookkeeping finished, or when
/// a stored answer is repeated to it: while the seat is held or revoked the reply is the
/// withheld answer (the phone shows it waiting and asks again after the hold), never the
/// ordinary success. `applied` says whether the action did something (it is then
/// `AppliedWithheld`, and the phone must not do it again) or nothing happened (`Withheld`).
pub(crate) async fn withheld_gate(
    engine: &EngineHandle,
    seat: u64,
    applied: bool,
) -> Result<(), SeatError> {
    match engine.delivery_open(seat).await {
        Ok(()) => Ok(()),
        Err(EngineError::Withheld { reason }) => Err(SeatError::Engine {
            cause: if applied {
                EngineError::AppliedWithheld { reason }
            } else {
                EngineError::Withheld { reason }
            },
        }),
        Err(error) => Err(error.into()),
    }
}

/// Takes `seat`'s lobby Ready back when it shows ready, and does nothing when it does not: a seat
/// that never said ready is not sent an Unready (which would count against its pace). Answers
/// whether the seat is not ready afterwards.
pub(crate) async fn take_ready_back(engine: &EngineHandle, seat: u64) -> Result<bool, SeatError> {
    let view = quiet_view(engine, seat).await?;
    if !is_ready(&view) {
        return Ok(true);
    }
    let _ = act(engine, seat, LobbyAction::Unready).await?;
    Ok(!is_ready(&quiet_view(engine, seat).await?))
}

/// Whether the view offers the seat the lobby action `action`.
pub(crate) fn offers(view: &wire::MachineView, action: LobbyAction) -> bool {
    let Some(wire::machine_view::Audience::Seat(seat)) = &view.audience else {
        return false;
    };
    seat.offers
        .iter()
        .any(|offer| offer.offer_id == action.key())
}

/// Whether the view is the lobby's: the table still gathers.
pub(crate) fn is_gathering(view: &wire::MachineView) -> bool {
    view.machine_id == lobby::MACHINE_ID
}

/// Whether the view says the seat said it is ready: the lobby offers it `unready`.
pub(crate) fn is_ready(view: &wire::MachineView) -> bool {
    offers(view, LobbyAction::Unready)
}

/// The top bit marks an operation id the seat layer made, far from the numbers a person types
/// and from the owner's own.
const OPERATION_BIT: u64 = 1 << 63;

/// How many requests' operation ids the seat layer remembers for retries.
const REMEMBERED_REQUESTS: usize = 8192;

/// The request a phone's lobby action is: who holds the seat, which seat, what it asked for and
/// the phone's per-request id. Nothing is compressed, so two requests never share a key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Request {
    holder: KeyHash,
    seat: u64,
    action: &'static str,
    said: u64,
}

/// The operation ids handed out, and the requests that got them, oldest first.
#[derive(Default)]
struct Operations {
    next: u64,
    by_request: HashMap<Request, u64>,
    order: VecDeque<Request>,
}

impl Operations {
    /// A new id: a counter under `OPERATION_BIT`, so no two ids are ever equal.
    fn fresh(&mut self) -> u64 {
        self.next += 1;
        OPERATION_BIT | self.next
    }

    /// The id of `request`: the same request is the same operation for as long as it is
    /// remembered, so a retry (after a refusal, a busy owner or a withheld receipt) is answered
    /// from what the first try did and never done again; any other request, another holder of
    /// the seat included, is another operation and never finds this one's receipt.
    fn of(&mut self, request: Request) -> u64 {
        if let Some(operation) = self.by_request.get(&request) {
            return *operation;
        }
        if self.order.len() == REMEMBERED_REQUESTS
            && let Some(oldest) = self.order.pop_front()
        {
            self.by_request.remove(&oldest);
        }
        let operation = self.fresh();
        self.by_request.insert(request.clone(), operation);
        self.order.push_back(request);
        operation
    }
}

/// The operation ids of this process's seat requests.
static OPERATIONS: Mutex<Option<Operations>> = Mutex::new(None);

/// The operation id of `request`, or a new one when it is `None` (an action with no `said`).
fn operation_of(request: Option<Request>) -> u64 {
    let mut guard = OPERATIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let operations = guard.get_or_insert_with(Operations::default);
    match request {
        Some(request) => operations.of(request),
        None => operations.fresh(),
    }
}

/// Submits the lobby action `action` as `seat` and reads what the table did.
pub(crate) async fn act(
    engine: &EngineHandle,
    seat: u64,
    action: LobbyAction,
) -> Result<ActionResult, SeatError> {
    submit(engine, seat, action, operation_of(None)).await
}

/// `act` for the request `said` of `holder` of the seat: a retry of that request is the same
/// operation, and no other holder or request ever is (`Operations::of`).
pub(crate) async fn act_as(
    engine: &EngineHandle,
    holder: &KeyHash,
    seat: u64,
    action: LobbyAction,
    said: u64,
) -> Result<ActionResult, SeatError> {
    let request = Request {
        holder: holder.clone(),
        seat,
        action: action.key(),
        said,
    };
    submit(engine, seat, action, operation_of(Some(request))).await
}

/// Submits `action` as `seat` under `operation` and reads what the table did.
async fn submit(
    engine: &EngineHandle,
    seat: u64,
    action: LobbyAction,
    operation: u64,
) -> Result<ActionResult, SeatError> {
    let intent = WireIntentBody {
        seat,
        intent: WireIntentKind::Tap {
            offer: action.key().to_owned(),
        },
        operation: Some(operation),
        machine: None,
        observed: None,
    };
    let response = match submit_intent(engine, &intent).await {
        Ok(response) => response,
        // The action ran and is committed; only its answer is withheld from the seat now. It
        // counts as applied for the table's bookkeeping, and the caller never runs it again;
        // what the phone is told is decided at the route (`withheld_gate`).
        Err(EngineError::AppliedWithheld { .. }) => return Ok(ActionResult::Applied),
        // The store will never take the checkpoint, so nothing of the action was kept, and the
        // owner answers this operation the same way for good. It is `not_applied`, which the
        // phone settles: its next tap is a new request with a new `said`, so a new operation,
        // never the rejected one again. The rejection's cause is in the owner's `COMMIT
        // rejected` line.
        Err(EngineError::CheckpointRejected { .. }) => return Err(SeatError::NotApplied),
        Err(error) => return Err(error.into()),
    };
    use wire::machine_receipt::Result as Outcome;
    use wire::submit_machine_intent_response::Outcome as Answer;
    let Some(Answer::Receipt(receipt)) = &response.outcome else {
        return Ok(ActionResult::NotApplied);
    };
    Ok(match &receipt.result {
        Some(Outcome::Applied(_)) => ActionResult::Applied,
        Some(Outcome::Declined(decline)) => ActionResult::Declined(decline.reason.clone()),
        _ => ActionResult::NotApplied,
    })
}

/// Whether the table has `seat` now: only an unseated seat is offered `join`, and a table that has
/// moved on from the lobby carried its seats with it.
pub(crate) fn is_seated(view: &wire::MachineView) -> bool {
    !offers(view, LobbyAction::Join)
}

/// The lobby's `join` as `seat`: a decline (the table is full) is `TableFull`.
async fn join(engine: &EngineHandle, seat: u64) -> Result<(), SeatError> {
    match act(engine, seat, LobbyAction::Join).await? {
        ActionResult::Applied => Ok(()),
        ActionResult::Declined(_) => Err(SeatError::TableFull),
        ActionResult::NotApplied => Err(SeatError::NotApplied),
    }
}

/// Seats `seat` at the table through the lobby's `join`, unless the table already has it; whether
/// it joined now.
pub(crate) async fn sit_down(engine: &EngineHandle, seat: u64) -> Result<bool, SeatError> {
    let view = quiet_view(engine, seat).await?;
    if is_seated(&view) {
        return Ok(false);
    }
    join(engine, seat).await?;
    Ok(true)
}

/// As [`sit_down`] for a path that looks at seats other than the caller's (presence): the table's
/// own state of the seat is read, so a hold of the seat does not hide that it is unseated.
pub(crate) async fn sit_down_held(engine: &EngineHandle, seat: u64) -> Result<bool, SeatError> {
    if is_seated(&authoritative(engine, seat).await?) {
        return Ok(false);
    }
    join(engine, seat).await?;
    Ok(true)
}

/// The first seat of `free` the table offers a join, seated through the lobby. A free seat the
/// table already has (a dev command seated it) is passed over; a table that has moved on from the
/// lobby takes no new seat (`GameStarted`).
pub(crate) async fn take_free_seat(engine: &EngineHandle, free: &[u64]) -> Result<u64, SeatError> {
    for seat in free {
        // A seat that is held right now is passed over; the next free one is tried.
        let Some(view) = peek(engine, *seat).await? else {
            continue;
        };
        if !is_gathering(&view) {
            return Err(SeatError::GameStarted);
        }
        if !is_seated(&view) {
            join(engine, *seat).await?;
            return Ok(*seat);
        }
    }
    Err(SeatError::TableFull)
}

#[cfg(test)]
mod operation_tests;
