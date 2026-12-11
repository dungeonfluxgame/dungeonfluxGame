//! The session page's state machine (`planning/placement-slices/P0-session-page.md` section 6).
//!
//! The server owns the table's state. The page asks for it on a timer, shows what the server
//! answers and offers the one action the server offers; an action carries the revision it was
//! offered under and an operation id, so a repeat of a lost action is answered by the table as it
//! is. One poll timer runs per screen. An action bumps the generation, which drops the armed
//! timer and any read still in flight, and the answer starts the polling again.
//!
//! | From | Event | To |
//! | --- | --- | --- |
//! | Idle | read answered | Idle; snapshot replaced; one timer re-armed |
//! | any | read answered under an older generation | dropped by the model's generation check |
//! | any | read failed | snapshot kept, "Reconnecting..."; retry after `min(poll * 2^k, 30 s)` |
//! | any | no good answer for 30 s | links marked out of date, TV button disabled |
//! | any | read 401, 403, 404 | snapshot and links cleared; error panel |
//! | Idle | action clicked | `Sending`; timer and in-flight read dropped |
//! | Sending | 2xx | Idle; snapshot from the reply; one timer re-armed |
//! | Sending | definite refusal | Idle; refusal shown; polling resumes |
//! | Sending | unknown outcome, 5xx, network | `Unconfirmed`; polling resumes; "Check again" |
//! | Unconfirmed | "Check again" | the same request again (same operation and revision) |
//! | any | page reloaded | an unconfirmed action is recalled from the tab's session storage |
//!
//! An unconfirmed action stays until its replay is answered, across a reload too (the runtime keeps
//! it in the tab's session storage): a newer revision from another person's change does not say
//! whether the lost action applied. The next read is due one interval after the last read
//! *started*, so a stop shows within one interval of a read that saw it; the links' freshness has
//! a timer of its own, which keeps running while an action is out.
//!
//! Every time here is the page's monotonic clock (`Model::elapsed_ms`, `performance.now()`), never
//! the wall clock: a change of the device's time neither stalls the polling nor marks the links
//! out of date. A timer that fires late sends what is due then; one that fires before its target
//! re-arms for the rest.

use super::{Effect, Intent, Model, OperationSlot, Remote, Screen};
use crate::{
    api::{ApiCall, Reply},
    wire::{ApiError, ErrorCode},
    wire_campaign::{
        GameLaunchView, PlacementAction, PlacementKind, PlacementView, Reason, TableActionRequest,
    },
};

/// After about this many reads of a table that is starting, the page says it is slow.
pub const SLOW_START_POLLS: u32 = 6;
/// A queued or starting table that has not changed for this long stops being asked about; "Try
/// again" asks again.
pub const GIVE_UP_MS: u64 = 10 * 60 * 1_000;
/// With no good answer for this long, the table's links may be out of date.
pub const STALE_LINK_MS: u64 = 30_000;
/// The longest the page waits between two failed reads.
const MAXIMUM_BACKOFF_MS: u64 = 30_000;
/// The server's deadline for one read of the table (`df_portal` `READ_DEADLINE`): a read that has
/// not answered by then is answered `unavailable`.
pub const READ_DEADLINE_MS: u64 = 2_000;
/// The server's deadline for one table action, authentication included.
pub const ACTION_DEADLINE_MS: u64 = 10_000;
/// How long the browser waits for one table read, from sending it to having its whole answer:
/// the server's deadline (which starts before authentication) and half a second for the network
/// and the decoding. The page's own clock decides, so the figures below hold whatever the server,
/// the network or the decoder does; a read that is not answered by then is a failed read
/// ("Reconnecting...").
pub const READ_CLIENT_TIMEOUT_MS: u64 = READ_DEADLINE_MS + 500;
/// The same for one table action.
pub const ACTION_CLIENT_TIMEOUT_MS: u64 = ACTION_DEADLINE_MS + 500;
/// The most time between a stop and the page showing it, with no action in flight and the
/// previous read answered: that read took at most its timeout, the next starts when it is answered
/// (or an interval after it started, if that is later; the interval is shorter than the timeout)
/// and is answered within its own timeout: 2.5 s + 2.5 s.
pub const STOP_VISIBLE_BOUND_MS: u64 = READ_CLIENT_TIMEOUT_MS + READ_CLIENT_TIMEOUT_MS;
/// The same with an action in flight: reads wait for its answer (at most its timeout), then the
/// next read is due an interval later and answered within its timeout.
pub const STOP_VISIBLE_WITH_ACTION_BOUND_MS: u64 =
    ACTION_CLIENT_TIMEOUT_MS + 2_000 + READ_CLIENT_TIMEOUT_MS;

/// The most the server's `poll_seconds` may stretch the interval: with the read timeout it keeps a
/// stop visible within `STOP_VISIBLE_BOUND_MS` (5 s), the parent's five seconds of
/// `planning/hosted-placement.md`.
const MAXIMUM_POLL_SECONDS: u32 = 2;

/// An action the person asked for, held until the server answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingTableAction {
    /// The account that asked for it (its stable id, which an email change does not alter): the
    /// action is replayed only by that account, and no other account on this device can send or
    /// erase it.
    pub account: String,
    /// The operation id the action was sent with and is replayed with.
    pub operation: String,
    /// What was asked for.
    pub action: PlacementAction,
    /// The table revision the person saw when asking.
    pub revision: u64,
}

impl PendingTableAction {
    fn call(&self, session_id: &str) -> ApiCall {
        let request = TableActionRequest {
            operation: self.operation.clone(),
            revision: self.revision,
        };
        let session_id = session_id.to_owned();
        match self.action {
            PlacementAction::OpenTable => ApiCall::OpenTable {
                session_id,
                request,
            },
            PlacementAction::RestartTable => ApiCall::RestartTable {
                session_id,
                request,
            },
        }
    }
}

/// Where the page's own action is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableSync {
    Idle,
    /// The action is being kept in the tab before it is sent; if it cannot be kept it is not sent.
    Keeping(PendingTableAction),
    /// The request is out; nothing is read until it is answered.
    Sending(PendingTableAction),
    /// The answer was lost: "Check again" sends the same request again.
    Unconfirmed(PendingTableAction),
}

/// What a person must do before a replayed action can be checked: the server refused the replay
/// before it looked up the action's receipt, so the action's outcome is still unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayBlock {
    /// Signed out (or the page's token lapsed): sign in again.
    SignIn,
    /// Too many requests: wait a moment.
    Wait,
    /// Not allowed to manage this table now (or not a member): the host can check the table.
    AskHost,
}

/// The session page: the table as the server last said it, and the page's own bookkeeping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayScreen {
    pub session_id: String,
    pub launch: Remote<GameLaunchView>,
    /// The operation id the next action will use.
    pub operation: Remote<String>,
    pub sync: TableSync,
    /// A definite refusal of the last action, shown until the table changes.
    pub refusal: Option<ApiError>,
    /// The action could not be kept in this tab, so it was not sent.
    pub storage_failed: bool,
    /// Why the last replay could not be checked, while the action stays unconfirmed.
    pub replay_block: Option<ReplayBlock>,
    /// The request out is a replay of an earlier action, not the action itself.
    sending_is_replay: bool,
    /// Another account on this device kept an action for this table.
    pub other_account_action: bool,
    /// The last read failed: the snapshot is kept and the page is asking again.
    pub reconnecting: bool,
    /// No good answer for `STALE_LINK_MS`: the links shown may be out of date.
    pub links_stale: bool,
    /// How many reads have found the table starting or queued.
    pub waiting_polls: u32,
    /// When the table was first seen queued or starting, without a break.
    waiting_since_ms: Option<u64>,
    /// The table has been starting or queued for `GIVE_UP_MS`; "Try again" asks again.
    pub polling_timed_out: bool,
    failures: u32,
    is_reading: bool,
    read_started_ms: u64,
    last_good_ms: u64,
    poll_due_ms: Option<u64>,
    /// The game launcher's settings, once the first read named the campaign.
    pub launcher: Option<Box<super::LauncherForm>>,
}

impl PlayScreen {
    /// The page for `session_id` as it is when it opens at `now_ms` (the page's monotonic clock,
    /// `Model::elapsed_ms`): nothing read yet, the first read counted as started then and the
    /// links' freshness measured from then.
    pub fn new(session_id: String, now_ms: u64) -> Self {
        Self {
            session_id,
            launch: Remote::Loading,
            operation: Remote::Loading,
            sync: TableSync::Idle,
            refusal: None,
            storage_failed: false,
            replay_block: None,
            sending_is_replay: false,
            other_account_action: false,
            reconnecting: false,
            links_stale: false,
            waiting_polls: 0,
            waiting_since_ms: None,
            polling_timed_out: false,
            failures: 0,
            is_reading: true,
            read_started_ms: now_ms,
            last_good_ms: now_ms,
            poll_due_ms: None,
            launcher: None,
        }
    }

    fn view(&self) -> Option<&GameLaunchView> {
        self.launch.ready()
    }

    /// Whether the table shows links, which can go out of date.
    fn shows_links(&self) -> bool {
        self.view().is_some_and(|view| view.table.has_links())
    }

    /// Whether nothing more will be asked of the server.
    fn is_finished(&self) -> bool {
        match &self.launch {
            Remote::Failed(error) => is_fatal(*error),
            Remote::Ready(view) => view.table.is_terminal() || self.polling_timed_out,
            Remote::Loading => false,
        }
    }
}

/// The interval between reads: the server's `poll_seconds`, at most two.
fn poll_ms(view: &GameLaunchView) -> u64 {
    u64::from(view.poll_seconds.clamp(1, MAXIMUM_POLL_SECONDS)) * 1_000
}

/// A read refused for good: the person has no table here (or is signed out). Anything else is
/// worth asking again.
fn is_fatal(error: ApiError) -> bool {
    matches!(
        error.code,
        ErrorCode::NotFound | ErrorCode::Forbidden | ErrorCode::SignedOut
    )
}

/// A refusal that comes before the server looks for an action's receipt (signed out, not allowed
/// to manage, not a member, a lapsed page token): for a replay it is no answer about the action.
fn is_replay_blocked(error: ApiError) -> Option<ReplayBlock> {
    match error.code {
        ErrorCode::SignedOut | ErrorCode::CsrfRefused => Some(ReplayBlock::SignIn),
        ErrorCode::Throttled => Some(ReplayBlock::Wait),
        ErrorCode::NotFound => Some(ReplayBlock::AskHost),
        ErrorCode::Forbidden
            if error
                .reason
                .is_none_or(|reason| reason == Reason::NotManager) =>
        {
            Some(ReplayBlock::AskHost)
        }
        _ => None,
    }
}

/// Whether an unanswered or failed action may still have happened.
fn is_unknown_outcome(error: ApiError) -> bool {
    matches!(
        error.code,
        ErrorCode::UnknownOutcome | ErrorCode::Unavailable | ErrorCode::Busy
    )
}

impl Model {
    pub(super) fn enter_play(&mut self, session_id: String) -> Vec<Effect> {
        self.screen = Screen::Play(PlayScreen::new(session_id.clone(), self.elapsed_ms));
        vec![
            self.api(ApiCall::GameLaunch {
                session_id: session_id.clone(),
            }),
            self.issue_operation(OperationSlot::Primary),
            Effect::RecallTableAction {
                session_id,
                account: self.account_key(),
            },
        ]
    }

    pub(super) fn play_intent(&mut self, intent: Intent) -> Vec<Effect> {
        match intent {
            Intent::OpenTable => self.begin_table_action(PlacementAction::OpenTable),
            Intent::RestartTable => self.begin_table_action(PlacementAction::RestartTable),
            Intent::CheckAgain => self.check_again(),
            Intent::DismissOtherAccountAction => self.dismiss_other_account_action(),
            Intent::CopyText(text) => vec![Effect::CopyText(text)],
            _ => Vec::new(),
        }
    }

    /// Sends the action the table offers, under the revision it was offered at. Anything else, or
    /// an action already in progress, is ignored.
    fn begin_table_action(&mut self, action: PlacementAction) -> Vec<Effect> {
        let account = self.account_key();
        let Screen::Play(screen) = &mut self.screen else {
            return Vec::new();
        };
        let Some(view) = screen.view() else {
            return Vec::new();
        };
        if account.is_empty()
            || screen.sync != TableSync::Idle
            || view.offered_action != Some(action)
        {
            return Vec::new();
        }
        let revision = view.revision;
        let Remote::Ready(operation) = std::mem::replace(&mut screen.operation, Remote::Loading)
        else {
            return Vec::new();
        };
        let pending = PendingTableAction {
            account,
            operation,
            action,
            revision,
        };
        screen.storage_failed = false;
        screen.refusal = None;
        screen.sync = TableSync::Keeping(pending.clone());
        // Kept in this tab before anything is sent: an action that cannot be kept is not sent.
        vec![Effect::RememberTableAction {
            session_id: screen.session_id.clone(),
            pending,
        }]
    }

    /// The tab answered whether it kept the action: send it, or give the operation back.
    pub(super) fn table_action_kept(&mut self, session_id: &str, is_kept: bool) -> Vec<Effect> {
        let Screen::Play(screen) = &mut self.screen else {
            return Vec::new();
        };
        let TableSync::Keeping(pending) = &screen.sync else {
            return Vec::new();
        };
        if screen.session_id != session_id {
            return Vec::new();
        }
        let pending = pending.clone();
        if is_kept {
            return self.send_table_action(pending, false);
        }
        screen.sync = TableSync::Idle;
        screen.operation = Remote::Ready(pending.operation);
        screen.storage_failed = true;
        Vec::new()
    }

    /// The signed-in account's stable id, by which the page keeps actions for it; its email when
    /// the server sent no id (one older than this page); empty when nobody is signed in.
    fn account_key(&self) -> String {
        self.account()
            .map(|account| {
                if account.id.is_empty() {
                    account.email.clone()
                } else {
                    account.id.clone()
                }
            })
            .unwrap_or_default()
    }

    /// Drops what another account kept on this device. Nothing is sent to the server.
    fn dismiss_other_account_action(&mut self) -> Vec<Effect> {
        let keep_account = self.account_key();
        let Screen::Play(screen) = &mut self.screen else {
            return Vec::new();
        };
        if !screen.other_account_action {
            return Vec::new();
        }
        screen.other_account_action = false;
        vec![Effect::ForgetOtherAccountActions {
            session_id: screen.session_id.clone(),
            keep_account,
        }]
    }

    fn check_again(&mut self) -> Vec<Effect> {
        let account = self.account_key();
        let Screen::Play(screen) = &mut self.screen else {
            return Vec::new();
        };
        let TableSync::Unconfirmed(pending) = &screen.sync else {
            return Vec::new();
        };
        // Only the account that asked for it replays it.
        if pending.account != account {
            return Vec::new();
        }
        let pending = pending.clone();
        self.send_table_action(pending, true)
    }

    /// Starts the request: a new generation drops the armed timer and any read in flight.
    fn send_table_action(&mut self, pending: PendingTableAction, is_replay: bool) -> Vec<Effect> {
        self.generation += 1;
        let generation = self.generation;
        let Screen::Play(screen) = &mut self.screen else {
            return Vec::new();
        };
        let call = pending.call(&screen.session_id);
        screen.sync = TableSync::Sending(pending);
        screen.sending_is_replay = is_replay;
        screen.replay_block = None;
        screen.refusal = None;
        screen.is_reading = false;
        screen.poll_due_ms = None;
        // The action was kept before this. The armed timer and any read in flight are cancelled
        // outright, and a new timer keeps the links' freshness cutoff while the action is out.
        let mut effects = vec![Effect::CancelPending, Effect::Api { generation, call }];
        effects.extend(self.arm_timer());
        effects
    }

    pub(super) fn play_reply(&mut self, reply: Reply) -> Vec<Effect> {
        match reply {
            Reply::GameLaunch(result) => self.read_answered(result),
            Reply::Table(result) => self.action_answered(result),
            _ => Vec::new(),
        }
    }

    fn read_answered(&mut self, result: Result<GameLaunchView, ApiError>) -> Vec<Effect> {
        let now_ms = self.elapsed_ms;
        let Screen::Play(screen) = &mut self.screen else {
            return Vec::new();
        };
        screen.is_reading = false;
        match result {
            Ok(view) => {
                let started_ms = screen.read_started_ms;
                screen.accept(view, now_ms, started_ms);
            }
            Err(error) if is_fatal(error) => {
                screen.launch = Remote::Failed(error);
                screen.poll_due_ms = None;
            }
            Err(error) => {
                // A read that failed for a reason that may pass: keep what is shown (or, with
                // nothing shown yet, the failure) and ask again, further apart each time.
                if screen.view().is_none() {
                    screen.launch = Remote::Failed(error);
                }
                screen.failures = screen.failures.saturating_add(1);
                screen.reconnecting = screen.view().is_some();
                let base = screen.view().map_or(1_000, poll_ms);
                let backoff = base
                    .saturating_mul(1_u64 << screen.failures.min(10))
                    .min(MAXIMUM_BACKOFF_MS);
                screen.poll_due_ms = Some(now_ms.saturating_add(backoff));
            }
        }
        let auto_live_session = if self.live_session_available()
            && self.starting_live_session == super::Submit::Idle
            && let Screen::Play(screen) = &self.screen
            && let Some(view) = screen.view()
            && view.table == PlacementView::NotOpened
            && view.can_manage
            && !view.change_in_progress
            && view.offered_action != Some(PlacementAction::OpenTable)
            && self
                .live_session
                .as_ref()
                .is_none_or(|live| live.session_id != screen.session_id)
        {
            Some(screen.session_id.clone())
        } else {
            None
        };
        let mut effects = self.arm_timer();
        if let Some(session_id) = auto_live_session {
            effects.extend(self.start_live_session(Some(session_id), None));
        }
        effects
    }

    fn action_answered(&mut self, result: Result<GameLaunchView, ApiError>) -> Vec<Effect> {
        let now_ms = self.elapsed_ms;
        let generation = self.generation;
        let Screen::Play(screen) = &mut self.screen else {
            return Vec::new();
        };
        let TableSync::Sending(pending) = std::mem::replace(&mut screen.sync, TableSync::Idle)
        else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        match result {
            Ok(view) => {
                screen.accept(view, now_ms, now_ms);
                effects.push(Effect::ForgetTableAction {
                    session_id: screen.session_id.clone(),
                    account: pending.account.clone(),
                });
                effects.push(Effect::IssueOperation {
                    generation,
                    slot: OperationSlot::Primary,
                });
            }
            Err(error) if screen.sending_is_replay && is_replay_blocked(error).is_some() => {
                // The server refused the replay before it looked up the action's receipt: that
                // says nothing about the action. It stays kept, and the person is told what to do.
                screen.sync = TableSync::Unconfirmed(pending);
                screen.replay_block = is_replay_blocked(error);
                screen.poll_due_ms = screen.view().map(|view| now_ms + poll_ms(view));
            }
            Err(error) if is_unknown_outcome(error) => {
                // Kept until its replay is answered: the page says "Check again", not the error.
                screen.sync = TableSync::Unconfirmed(pending);
                screen.poll_due_ms = screen.view().map(|view| now_ms + poll_ms(view));
            }
            Err(error) => {
                // A definite answer: nothing changed, or the table is no longer what the action
                // was for. A stale revision shows the latest straight away.
                screen.refusal = Some(error);
                effects.push(Effect::ForgetTableAction {
                    session_id: screen.session_id.clone(),
                    account: pending.account.clone(),
                });
                let refresh = error.reason == Some(Reason::StaleRevision)
                    || error.reason == Some(Reason::OperationReused);
                screen.poll_due_ms = Some(if refresh {
                    now_ms
                } else {
                    now_ms + screen.view().map_or(1_000, poll_ms)
                });
                effects.push(Effect::IssueOperation {
                    generation,
                    slot: OperationSlot::Primary,
                });
            }
        }
        effects.extend(self.arm_timer());
        effects
    }

    /// The timer fired: mark stale links, send the read that is due and arm what is next.
    pub(super) fn refresh_play(&mut self) -> Vec<Effect> {
        let now_ms = self.elapsed_ms;
        let generation = self.generation;
        let Screen::Play(screen) = &mut self.screen else {
            return Vec::new();
        };
        if screen.shows_links() && now_ms.saturating_sub(screen.last_good_ms) >= STALE_LINK_MS {
            screen.links_stale = true;
        }
        let mut effects = Vec::new();
        if matches!(screen.sync, TableSync::Sending(_)) {
            effects.extend(self.arm_timer());
            return effects;
        }
        if screen.poll_due_ms.is_some_and(|due| now_ms >= due)
            && !screen.is_reading
            && !screen.is_finished()
        {
            screen.is_reading = true;
            screen.read_started_ms = now_ms;
            screen.poll_due_ms = None;
            effects.push(Effect::Api {
                generation,
                call: ApiCall::GameLaunch {
                    session_id: screen.session_id.clone(),
                },
            });
        }
        effects.extend(self.arm_timer());
        effects
    }

    /// Arms the page's one poll timer for the sooner of the next read and the moment the links go
    /// out of date, replacing the one armed before (the runtime cancels its handle), or cancels it
    /// when nothing more is due.
    fn arm_timer(&mut self) -> Vec<Effect> {
        let now_ms = self.elapsed_ms;
        let generation = self.generation;
        let Screen::Play(screen) = &mut self.screen else {
            return Vec::new();
        };
        let stale_at = (screen.shows_links() && !screen.links_stale)
            .then(|| screen.last_good_ms.saturating_add(STALE_LINK_MS));
        let target = if screen.is_finished() {
            None
        } else {
            [screen.poll_due_ms, stale_at].into_iter().flatten().min()
        };
        let Some(target) = target else {
            return vec![Effect::CancelPoll];
        };
        let delay_ms = u32::try_from(target.saturating_sub(now_ms).max(1)).unwrap_or(u32::MAX);
        vec![Effect::PollAfter {
            generation,
            delay_ms,
        }]
    }
}

impl PlayScreen {
    /// Takes a table read or an action's answer as the snapshot and schedules the next read.
    fn accept(&mut self, view: GameLaunchView, now_ms: u64, started_ms: u64) {
        self.failures = 0;
        self.reconnecting = false;
        self.links_stale = false;
        self.last_good_ms = now_ms;
        if self.view().is_none_or(|old| old.revision != view.revision) {
            self.refusal = None;
        }
        let interval = poll_ms(&view);
        if matches!(
            view.table,
            PlacementView::Queued { .. } | PlacementView::Starting { .. }
        ) {
            let since = *self.waiting_since_ms.get_or_insert(now_ms);
            self.waiting_polls = self.waiting_polls.saturating_add(1);
            if now_ms.saturating_sub(since) >= GIVE_UP_MS {
                self.polling_timed_out = true;
            }
        } else {
            self.waiting_since_ms = None;
            self.waiting_polls = 0;
        }
        // The next read is one interval after this one started, not after it was answered.
        self.poll_due_ms = (!view.table.is_terminal() && !self.polling_timed_out)
            .then(|| started_ms.saturating_add(interval).max(now_ms));
        self.launch = Remote::Ready(view);
    }
}

impl Model {
    /// The step of the table the page has drawn, if it shows one: the session, the revision and
    /// the state. What the runtime reports once the patch is applied. Nothing is shown while the
    /// "couldn't start your table" panel replaces the table panel: that step is not drawn.
    pub fn shown_table(&self) -> Option<(String, u64, PlacementKind)> {
        let Screen::Play(screen) = &self.screen else {
            return None;
        };
        if screen.polling_timed_out {
            return None;
        }
        let view = screen.view().filter(|view| view.reports_seen)?;
        Some((screen.session_id.clone(), view.revision, view.table.kind()))
    }

    /// The unconfirmed action the tab kept across a reload comes back as unconfirmed again.
    pub(super) fn table_action_recalled(
        &mut self,
        session_id: &str,
        own: Option<PendingTableAction>,
        has_other_account: bool,
    ) -> Vec<Effect> {
        let account = self.account_key();
        let Screen::Play(screen) = &mut self.screen else {
            return Vec::new();
        };
        if screen.session_id != session_id {
            return Vec::new();
        }
        screen.other_account_action = has_other_account;
        if let Some(pending) = own
            && pending.account == account
            && screen.sync == TableSync::Idle
        {
            screen.sync = TableSync::Unconfirmed(pending);
        }
        Vec::new()
    }
}
