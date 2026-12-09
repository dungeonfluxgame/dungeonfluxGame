//! The session page's API: `GET /app/api/sessions/:id/game` reads the table and
//! `POST .../open-table` and `.../restart` change it
//! (`planning/placement-slices/P0-session-page.md` sections 3 and 4).
//!
//! The placement owner decides the table and admits every action; the portal only authenticates,
//! asks once (the table and the caller's authority come from one placement read), and builds the
//! one reply every route answers with (`launch_view`): the table, what this person may do now
//! under that authority, and links that are checked to be exactly the
//! table's own before a browser sees them.

use std::{sync::Arc, time::Duration};

use axum::{
    extract::{Extension, Path, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use tokio::time::Instant;

use df_account_app::wire::{Accepted, ErrorCode};
use df_account_app::wire_campaign::{
    GameLaunchView, OfferInput, PlacementAction, PlacementFailureKey, PlacementView, PolicyDenial,
    StartView, StopReason, TableActionRequest, TableSeenRequest, offer,
};
use df_customer::{AccountStore, Authenticated, EmailSender};
use df_types::SessionId;

use super::{
    guard::{ApiBody, ApiFailure, ApiResult, SessionPost, SignedIn, reply},
    ids,
    ports::{Actor, PortError, Ports, TablePhase, TablePlacement, TableSnapshot},
    state::{AppApiState, DispatchScope, DispatchedWork, TableTasks},
    table_origin::{LinkRefusal, TableOrigin},
};

/// One read of the table, with its projection, must answer within this long. With the page's
/// polling interval it bounds how long a stop can wait (`state/table_flow.rs`).
pub(super) const READ_DEADLINE: Duration = Duration::from_secs(2);
/// One action, its commit and the projection of its answer, must answer within this long.
const ACTION_DEADLINE: Duration = Duration::from_secs(10);
/// How long an action is given in all; it is cancelled then, so none runs unbounded.
const ACTION_LIMIT: Duration = Duration::from_secs(60);

fn actor(caller: &Authenticated) -> Actor {
    super::campaign::actor(caller)
}

/// Why a reply was built without the table's links (the audit line carries the key only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Rejection {
    Link(LinkRefusal),
    MissingLinks,
    Qr,
}

impl Rejection {
    const fn key(self) -> &'static str {
        match self {
            Self::Link(refusal) => refusal.key(),
            Self::MissingLinks => "missing_links",
            Self::Qr => "qr",
        }
    }
}

/// The one reply builder: GET, both POSTs and every replay use it, under the authority the
/// snapshot itself carries (read by the placement port in the same step as the table). A table
/// that has ended shows as ended whatever the snapshot says;
/// links that do not check out, or are missing when the table should have them, replace the
/// table with a failure and offer nothing.
pub(super) fn launch_view(
    origin: &TableOrigin,
    session_hex: &str,
    snapshot: TableSnapshot,
) -> (GameLaunchView, Option<Rejection>) {
    let TableSnapshot {
        revision,
        mut table,
        start,
        funding,
        scope,
        change_in_progress,
        is_simulated,
        placement_available,
        reports_seen,
        links,
    } = snapshot;
    let phase_needs_funding = scope.phase.needs_funding();
    if scope.phase == TablePhase::Ended {
        table = PlacementView::Stopped {
            reason: StopReason::Ended,
        };
    }
    let mut display_url = None;
    let mut join_url = None;
    let mut join_qr = None;
    let mut room_code = None;
    let mut rejection = None;
    if table.has_links() {
        match links {
            None => rejection = Some(Rejection::MissingLinks),
            Some(found) => {
                let display = found.display_url.filter(|_| scope.can_manage);
                let checked = display
                    .as_deref()
                    .map_or(Ok(()), |url| origin.check_display(session_hex, url))
                    .and_then(|()| {
                        origin.check_join(session_hex, &found.join_url, &found.room_code)
                    });
                match checked {
                    Err(refusal) => rejection = Some(Rejection::Link(refusal)),
                    Ok(()) => match df_qr::qr_modules(&found.join_url) {
                        Ok(modules) if modules.is_valid() => {
                            display_url = display;
                            join_qr = Some(modules);
                            join_url = Some(found.join_url);
                            room_code = Some(found.room_code);
                        }
                        _ => rejection = Some(Rejection::Qr),
                    },
                }
            }
        }
    }
    if rejection.is_some() {
        table = PlacementView::Failed {
            cause: PlacementFailureKey::Unavailable,
            can_retry: false,
        };
    }
    let decided = offer(&OfferInput {
        table: &table,
        can_manage: scope.can_manage,
        funding,
        change_in_progress,
        phase_needs_funding,
        placement_available,
    });
    let view = GameLaunchView {
        session_id: session_hex.to_owned(),
        campaign_id: ids::hex(scope.campaign.as_bytes()),
        campaign_name: scope.campaign_name,
        has_started: scope.phase.has_started(),
        can_manage: scope.can_manage,
        poll_seconds: scope.poll_seconds,
        revision,
        start: if table == PlacementView::Ready {
            start
        } else {
            StartView::NotRequested
        },
        table,
        offered_action: decided.action,
        change_in_progress,
        is_simulated,
        reports_seen,
        // Only a lobby's credit is set up in the lobby; a session being prepared settles its own.
        funding_needed: scope.can_manage
            && decided.denial == Some(PolicyDenial::Funding)
            && scope.phase == TablePhase::Lobby,
        display_url,
        join_url,
        join_qr,
        room_code,
    };
    (view, rejection)
}

/// How long a request is given and what a reply finished after it is answered with.
#[derive(Clone, Copy)]
pub(super) struct Timing {
    pub started: Instant,
    pub deadline: Duration,
    pub late: ErrorCode,
}

/// Projects a snapshot to the one reply every route answers with, and why links were refused, if
/// they were. Blocking work (the QR code and the serialization): callers run it under
/// `project_within`.
fn project(
    origin: &TableOrigin,
    session: SessionId,
    snapshot: TableSnapshot,
) -> Result<(Response, Option<Rejection>), ApiFailure> {
    let session_hex = ids::hex(session.as_bytes());
    let (view, rejection) = launch_view(origin, &session_hex, snapshot);
    Ok((reply(view)?.into_response(), rejection))
}

/// Runs `project` as blocking work owned by `tasks`, under what is left of the deadline since the
/// request started, and refuses a reply that was finished after it: a page is never answered with
/// what it had stopped waiting for, nothing is queued once the time is over, and the executor is
/// never held by the QR code or the serialization. The refusal of the table's links is recorded
/// here, on the request's own task, so it carries the request's trace.
pub(super) async fn project_within(
    origin: &Arc<TableOrigin>,
    tasks: &TableTasks,
    session: SessionId,
    snapshot: TableSnapshot,
    timing: Timing,
) -> Result<Response, ApiFailure> {
    let left = timing.deadline.saturating_sub(timing.started.elapsed());
    if left.is_zero() {
        return Err(ApiFailure::of(timing.late));
    }
    let origin = Arc::clone(origin);
    let (done, finished) = tokio::sync::oneshot::channel();
    tasks.spawn_blocking(move || {
        let _ = done.send(project(&origin, session, snapshot));
    })?;
    match tokio::time::timeout(left, finished).await {
        Ok(Ok(projected)) if timing.started.elapsed() <= timing.deadline => {
            let (response, rejection) = projected?;
            if let Some(rejection) = rejection {
                df_observe::record_audit_line(
                    "portal.table_projection_rejected",
                    format!(
                        "SESSION table_projection_rejected session={} reason={}",
                        ids::hex(session.as_bytes()),
                        rejection.key()
                    ),
                );
            }
            Ok(response)
        }
        _ => Err(ApiFailure::of(timing.late)),
    }
}

/// The route's own deadline, started before authentication: a read that has not answered by
/// `READ_DEADLINE` after it reached its route is answered `unavailable`.
pub(super) async fn read_deadline(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    match tokio::time::timeout(READ_DEADLINE, next.run(request)).await {
        Ok(response) => response,
        Err(_) => ApiFailure::of(ErrorCode::Unavailable).into_response(),
    }
}

/// The same for an action, with `ACTION_DEADLINE`: `unknown_outcome`, because it may have applied.
pub(super) async fn action_deadline(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    match tokio::time::timeout(ACTION_DEADLINE, next.run(request)).await {
        Ok(response) => response,
        Err(_) => ApiFailure::of(ErrorCode::UnknownOutcome).into_response(),
    }
}

pub(super) async fn game<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SignedIn(caller): SignedIn,
    Path(session_id): Path<String>,
) -> Result<Response, ApiFailure> {
    let session = ids::session(&session_id)?;
    let who = actor(&caller);
    let timing = Timing {
        started: Instant::now(),
        deadline: READ_DEADLINE,
        late: ErrorCode::Unavailable,
    };
    // One deadline over the whole handler: the read, the QR and the serialization.
    let whole = async {
        let snapshot = state.ports.placement().table(&who, session).await?;
        project_within(
            &state.table_origin,
            &state.table_tasks,
            session,
            snapshot,
            timing,
        )
        .await
    };
    match tokio::time::timeout(READ_DEADLINE, whole).await {
        Ok(response) => response,
        Err(_) => Err(ApiFailure::of(ErrorCode::Unavailable)),
    }
}

/// `POST .../seen`: the page says it has drawn this step of the table. Only this, never the read
/// itself, lets a preview count a person as having seen a step.
pub(super) async fn table_seen<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    SessionPost(caller): SessionPost,
    Path(session_id): Path<String>,
    ApiBody(body): ApiBody<TableSeenRequest>,
) -> ApiResult<Accepted> {
    let session = ids::session(&session_id)?;
    state
        .ports
        .placement()
        .acknowledge(&actor(&caller), session, body.revision, body.step)
        .await?;
    reply(Accepted { accepted: true })
}

pub(super) async fn open_table<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    scope: Option<Extension<DispatchScope>>,
    headers: HeaderMap,
    SessionPost(caller): SessionPost,
    Path(session_id): Path<String>,
    ApiBody(body): ApiBody<TableActionRequest>,
) -> Result<Response, ApiFailure> {
    act(
        state,
        scope.map(|Extension(scope)| scope),
        &headers,
        caller,
        session_id,
        body,
        PlacementAction::OpenTable,
    )
    .await
}

pub(super) async fn restart_table<S: AccountStore, M: EmailSender, P: Ports>(
    State(state): State<AppApiState<S, M, P>>,
    scope: Option<Extension<DispatchScope>>,
    headers: HeaderMap,
    SessionPost(caller): SessionPost,
    Path(session_id): Path<String>,
    ApiBody(body): ApiBody<TableActionRequest>,
) -> Result<Response, ApiFailure> {
    act(
        state,
        scope.map(|Extension(scope)| scope),
        &headers,
        caller,
        session_id,
        body,
        PlacementAction::RestartTable,
    )
    .await
}

/// The audit line of an action: no link, token or code, only the closed words.
fn action_line(session_hex: &str, operation_hash: u64, action: &str, result: &str) -> String {
    let who = format!("session={session_hex} op={operation_hash:016x}");
    format!("SESSION table_action {who} action={action} result={result}")
}

/// What the owned action task tells the waiting request: whether the action applied (the reply is
/// built from a read after it, `table_after_commit`).
type ActionOutcome = Result<(), PortError>;

/// The terminal record of one admitted action. It is made when the action is admitted, before its
/// task is spawned, and written when the action ends; if the task is dropped before that
/// (cancelled at shutdown before or after it first ran, or unwound) the drop writes it as
/// `abandoned`: every admitted action leaves exactly one terminal record.
struct ActionRecord {
    session_hex: String,
    operation_hash: u64,
    action: &'static str,
    is_written: bool,
}

impl ActionRecord {
    fn write(&mut self, result: &str) -> String {
        self.is_written = true;
        let line = action_line(&self.session_hex, self.operation_hash, self.action, result);
        df_observe::record_audit_line("portal.table_action", line.clone());
        line
    }
}

impl Drop for ActionRecord {
    fn drop(&mut self) {
        if !self.is_written {
            self.write("abandoned");
        }
    }
}

/// The table as it is now, read after the action committed, which the reply is built from: a
/// fresh read (`TablePlacement::table`) comes after the commit, so it shows the change, and with it
/// whatever happened since (the table stopped, the caller demoted) under the caller's authority
/// now. The commit's own snapshot is never projected, so it cannot republish a stopped table's
/// links or a demoted manager's television credential. A failed read is an unknown outcome (the
/// replay answers).
async fn table_after_commit<P: Ports>(
    ports: &P,
    who: &Actor,
    session: SessionId,
    timing: Timing,
) -> Result<TableSnapshot, ApiFailure> {
    let left = timing.deadline.saturating_sub(timing.started.elapsed());
    match tokio::time::timeout(left, ports.placement().table(who, session)).await {
        Ok(Ok(now)) => Ok(now),
        _ => Err(ApiFailure::of(timing.late)),
    }
}

/// One action, owned by a tracked task of the state (`TableTasks`): it ends, and is recorded,
/// whether or not the request that asked for it is still there to hear. The request waits for it
/// for `ACTION_DEADLINE`; the task itself is given `ACTION_LIMIT` and is cancelled then, and at
/// shutdown it is cancelled and recorded as abandoned. It runs inside the request's trace scope.
async fn act<S: AccountStore, M: EmailSender, P: Ports>(
    state: AppApiState<S, M, P>,
    scope: Option<DispatchScope>,
    headers: &HeaderMap,
    caller: Authenticated,
    session_id: String,
    body: TableActionRequest,
    action: PlacementAction,
) -> Result<Response, ApiFailure> {
    let session = ids::session(&session_id)?;
    let operation = ids::operation(&body.operation)?;
    let who = actor(&caller);
    let started = Instant::now();
    let trace_parent = headers
        .get("traceparent")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let (answer_to, answered) = tokio::sync::oneshot::channel::<ActionOutcome>();
    let ports = Arc::clone(&state.ports);
    let revision = body.revision;
    // Made here, not when the task first runs: a task cancelled before it ever ran still drops
    // it, and so still leaves its record.
    let mut record = ActionRecord {
        session_hex: ids::hex(session.as_bytes()),
        operation_hash: df_observe::operation_hash(operation.as_bytes()),
        action: action.key(),
        is_written: false,
    };
    let work = {
        let ports = Arc::clone(&ports);
        let who = who.clone();
        async move {
            let mut span = df_observe::begin(
                &df_observe::OperationContext {
                    trace_parent,
                    build: env!("CARGO_PKG_VERSION").to_owned(),
                },
                "portal.table_action",
            );
            let run = async {
                match action {
                    PlacementAction::OpenTable => {
                        ports
                            .placement()
                            .open_table(&who, session, operation, revision)
                            .await
                    }
                    PlacementAction::RestartTable => {
                        ports
                            .placement()
                            .restart_table(&who, session, operation, revision)
                            .await
                    }
                }
            };
            let outcome = tokio::time::timeout(ACTION_LIMIT, run).await;
            let result = match &outcome {
                Ok(Ok(_)) => "ok",
                Ok(Err(error)) => refusal_key(*error),
                // Cancelled at its limit: the action did not answer in time and is not left
                // running.
                Err(_) => "expired",
            };
            let line = record.write(result);
            if started.elapsed() > ACTION_DEADLINE {
                // The request gave up before this ended: its replay finds the receipt, and this
                // says so.
                df_observe::record_audit_line("portal.table_action_late", line);
            }
            span.event(
                "table_action",
                &[
                    ("action", action.key().to_owned()),
                    ("result", result.to_owned()),
                ],
            );
            span.finish_audit_record();
            // The request may be gone (a disconnect); the outcome is recorded either way.
            let _ = answer_to.send(match outcome {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(error)) => Err(error),
                Err(_) => Err(PortError::UnknownOutcome),
            });
        }
    };
    let work: DispatchedWork = Box::pin(work);
    state.table_tasks.spawn(match &scope {
        Some(scope) => scope.wrap(work),
        None => work,
    })?;
    let timing = Timing {
        started,
        deadline: ACTION_DEADLINE,
        late: ErrorCode::UnknownOutcome,
    };
    match tokio::time::timeout(ACTION_DEADLINE, answered).await {
        Ok(Ok(Ok(()))) => {
            let snapshot = table_after_commit(&*ports, &who, session, timing).await?;
            project_within(
                &state.table_origin,
                &state.table_tasks,
                session,
                snapshot,
                timing,
            )
            .await
        }
        Ok(Ok(Err(error))) => Err(ApiFailure::from(error)),
        // The reply is lost or late: the action may or may not have applied; its replay answers.
        Ok(Err(_)) | Err(_) => Err(ApiFailure::of(ErrorCode::UnknownOutcome)),
    }
}

/// The audit word for a refusal: the reason where it has one, never a link or a token.
fn refusal_key(error: PortError) -> &'static str {
    match error {
        PortError::NotFound => "not_found",
        PortError::Forbidden => "forbidden",
        PortError::Throttled => "throttled",
        PortError::Unavailable => "unavailable",
        PortError::Busy => "busy",
        PortError::UnknownOutcome => "unknown",
        PortError::Refused(_) => "refused",
        PortError::Because(_, reason) => {
            use df_account_app::wire_campaign::Reason;
            match reason {
                Reason::NotManager => "not_manager",
                Reason::NotFunded => "not_funded",
                Reason::NotOpenable => "not_openable",
                Reason::IntentOpen => "intent_open",
                Reason::OperationReused => "operation_reused",
                Reason::StaleRevision => "stale_revision",
                _ => "refused",
            }
        }
    }
}

/// `POST /lobby/start` is disabled: the table opens from the session page. It calls nothing and
/// answers a refusal (`not_openable`).
pub(super) async fn lobby_start_disabled<S: AccountStore, M: EmailSender, P: Ports>(
    State(_state): State<AppApiState<S, M, P>>,
    SessionPost(_caller): SessionPost,
    Path(_session_id): Path<String>,
) -> ApiResult<GameLaunchView> {
    Err(ApiFailure::from(PortError::NOT_OPENABLE))
}
