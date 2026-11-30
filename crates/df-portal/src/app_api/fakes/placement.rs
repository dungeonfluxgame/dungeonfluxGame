//! Fake table placement, the stand-in for the real placement owner (A1). Each session has a
//! cursor along a scripted scenario: the table's state before anyone acts, then what happens after
//! each action (`open_table`, `restart_table`) and as time or the preview's control moves it on.
//!
//! It meets the whole `TablePlacement` contract: reads change nothing, an action is admitted by
//! `df_campaign_wire::table::offer` at commit, is compare-and-set on a revision that never
//! repeats within the process, and is recorded as a receipt so a repeat is answered by the table
//! as it is now. Authority and funding are read inside the same step as the decision (the campaign
//! fake's scope and the finance fake's host credit).

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use df_account_app::wire_campaign::{
    FundingState, PlacementAction, PlacementCause, PlacementInput, PlacementKind, PlacementView,
    QueueEnd, StartReasonKey, StartStage, StartView, StopReason, offer, project,
};
use df_customer::Clock;
use df_types::{AccountId, OperationId, SessionId};

use super::{FakeCampaigns, FakeFinance, fresh_hex, lock};
use crate::app_api::{
    ids,
    ports::{
        Actor, PortError, PortResult, TableLinks, TablePhase, TablePlacement, TableScope,
        TableSnapshot,
    },
    table_origin::TableOrigin,
};
use df_account_app::wire_campaign::OfferInput;

/// Revisions come from one process-wide counter: a value is never given twice, so a revision a
/// page holds can never match a later table state.
static REVISIONS: AtomicU64 = AtomicU64::new(1);

fn next_revision() -> u64 {
    REVISIONS.fetch_add(1, Ordering::Relaxed)
}

/// The most sessions' cursors kept; the oldest is dropped (a returning session starts over under a
/// new revision).
const MAXIMUM_CURSORS: usize = 64;
/// How long an applied operation is remembered.
const RECEIPT_LIFETIME_MS: u64 = 10 * 60 * 1_000;
/// The most receipts kept for one session.
const MAXIMUM_RECEIPTS: usize = 256;
/// The preview's default pause when an observer has not yet seen a step.
const DEFAULT_HOLD_MAX_MS: u64 = 60_000;
/// The most reads the control can make fail at once.
const MAXIMUM_FAILED_READS: u32 = 20;
/// The most skipped-observer notes the report keeps.
const MAXIMUM_SKIPPED_NOTES: usize = 32;

/// A scripted table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlacementScenario {
    Intro,
    ReadyQuickly,
    QueuedThenReady,
    SlowStart,
    FailsCapacity,
    FailsNotFunded,
    FailsProviderKey,
    FailsStoreFault,
    FailsStoreUnavailable,
    FailsUnavailable,
    FailsRelease,
    StartSequence,
    Unresponsive,
    Asleep,
    Crashed,
    Ended,
    Abandoned,
    Superseded,
}

impl PlacementScenario {
    /// Every scenario, in the order the control lists them.
    pub const ALL: [Self; 18] = [
        Self::Intro,
        Self::ReadyQuickly,
        Self::QueuedThenReady,
        Self::SlowStart,
        Self::FailsCapacity,
        Self::FailsNotFunded,
        Self::FailsProviderKey,
        Self::FailsStoreFault,
        Self::FailsStoreUnavailable,
        Self::FailsUnavailable,
        Self::FailsRelease,
        Self::StartSequence,
        Self::Unresponsive,
        Self::Asleep,
        Self::Crashed,
        Self::Ended,
        Self::Abandoned,
        Self::Superseded,
    ];

    /// The name the preview control uses.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Intro => "intro",
            Self::ReadyQuickly => "ready_quickly",
            Self::QueuedThenReady => "queued_then_ready",
            Self::SlowStart => "slow_start",
            Self::FailsCapacity => "fails_capacity",
            Self::FailsNotFunded => "fails_not_funded",
            Self::FailsProviderKey => "fails_provider_key",
            Self::FailsStoreFault => "fails_store_fault",
            Self::FailsStoreUnavailable => "fails_store_unavailable",
            Self::FailsUnavailable => "fails_unavailable",
            Self::FailsRelease => "fails_release",
            Self::StartSequence => "start_sequence",
            Self::Unresponsive => "unresponsive",
            Self::Asleep => "asleep",
            Self::Crashed => "crashed",
            Self::Ended => "ended",
            Self::Abandoned => "abandoned",
            Self::Superseded => "superseded",
        }
    }

    /// The scenario the control calls `key`.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|scenario| scenario.key() == key)
    }
}

/// Where a lost reply is lost, for the tests and the preview: before the action commits (nothing
/// happened) or after (it applied and the answer never came).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LossPoint {
    BeforeCommit,
    AfterCommit,
}

#[derive(Clone, Debug)]
struct Step {
    input: PlacementInput,
    start: StartView,
}

fn stage(stage: StartStage) -> Step {
    Step {
        input: PlacementInput::Stage { stage, since_ms: 0 },
        start: StartView::NotRequested,
    }
}

fn plain(input: PlacementInput) -> Step {
    Step {
        input,
        start: StartView::NotRequested,
    }
}

fn ready(start: StartView) -> Step {
    Step {
        input: PlacementInput::Ready,
        start,
    }
}

fn failed_cause(cause: PlacementCause) -> Step {
    plain(PlacementInput::Cause {
        cause,
        since_ms: 0,
        waited_ms: 0,
        wait_limit_ms: 600_000,
    })
}

/// The shared path back to a ready table after a restart or a wake.
fn recovery() -> Vec<Step> {
    vec![
        stage(StartStage::Placing),
        stage(StartStage::Booting),
        ready(StartView::NotRequested),
    ]
}

/// Phases: the first is the table before anyone acts; each action moves to the next phase's
/// first step, and the control's `advance` moves along a phase.
fn phases(scenario: PlacementScenario) -> Vec<Vec<Step>> {
    let idle = || vec![plain(PlacementInput::Idle)];
    let failure = |cause: PlacementCause| {
        vec![
            idle(),
            vec![stage(StartStage::Placing), failed_cause(cause)],
            recovery(),
        ]
    };
    let at_rest = |input: PlacementInput| vec![vec![plain(input)], recovery()];
    match scenario {
        PlacementScenario::Intro => vec![idle(), recovery()],
        PlacementScenario::ReadyQuickly => vec![
            idle(),
            vec![stage(StartStage::Placing), ready(StartView::NotRequested)],
        ],
        PlacementScenario::QueuedThenReady => vec![
            idle(),
            vec![
                plain(PlacementInput::Queued { position: 2 }),
                plain(PlacementInput::Queued { position: 1 }),
                stage(StartStage::Placing),
                stage(StartStage::Booting),
                stage(StartStage::OpeningLobby),
                stage(StartStage::PublishingRoute),
                ready(StartView::NotRequested),
            ],
        ],
        PlacementScenario::SlowStart => {
            let mut steps = vec![stage(StartStage::Booting); slow_start_steps()];
            steps.push(ready(StartView::NotRequested));
            vec![idle(), steps]
        }
        PlacementScenario::FailsCapacity => vec![
            idle(),
            vec![
                stage(StartStage::Placing),
                plain(PlacementInput::Queue {
                    end: QueueEnd::Capacity,
                }),
            ],
            recovery(),
        ],
        PlacementScenario::FailsNotFunded => vec![
            idle(),
            vec![
                stage(StartStage::Placing),
                plain(PlacementInput::Queue {
                    end: QueueEnd::NotFunded,
                }),
            ],
            recovery(),
        ],
        PlacementScenario::FailsProviderKey => failure(PlacementCause::ProviderKeyMissing),
        PlacementScenario::FailsStoreFault => failure(PlacementCause::StoreFault),
        PlacementScenario::FailsStoreUnavailable => failure(PlacementCause::StoreUnavailable),
        PlacementScenario::FailsUnavailable => failure(PlacementCause::SpawnFailed),
        PlacementScenario::FailsRelease => vec![
            idle(),
            vec![
                stage(StartStage::Placing),
                failed_cause(PlacementCause::PackInvalid),
            ],
        ],
        PlacementScenario::StartSequence => vec![
            idle(),
            vec![
                stage(StartStage::Placing),
                stage(StartStage::Booting),
                ready(StartView::NotRequested),
                ready(StartView::Preparing),
                ready(StartView::Refused {
                    reasons: vec![
                        StartReasonKey::HeroNotReady,
                        StartReasonKey::OpeningNotReady,
                    ],
                }),
                ready(StartView::Preparing),
                ready(StartView::Granted),
                ready(StartView::Starting),
                ready(StartView::Active),
            ],
        ],
        PlacementScenario::Unresponsive => at_rest(PlacementInput::Unresponsive { since_ms: 0 }),
        PlacementScenario::Asleep => at_rest(PlacementInput::Asleep { since_ms: 0 }),
        PlacementScenario::Crashed => at_rest(PlacementInput::Stopped {
            reason: StopReason::Crashed,
        }),
        PlacementScenario::Ended => at_rest_final(StopReason::Ended),
        PlacementScenario::Abandoned => at_rest_final(StopReason::Abandoned),
        PlacementScenario::Superseded => at_rest_final(StopReason::Superseded),
    }
}

fn at_rest_final(reason: StopReason) -> Vec<Vec<Step>> {
    vec![vec![plain(PlacementInput::Stopped { reason })]]
}

/// A slow start is shown as slow after the page's own count of reads, plus two.
fn slow_start_steps() -> usize {
    usize::try_from(df_account_app::state::SLOW_START_POLLS).unwrap_or(6) + 2
}

struct Cursor {
    scenario: PlacementScenario,
    phase: usize,
    step: usize,
    revision: u64,
    /// The labels of the accounts that reported drawing this step since it began.
    seen: HashSet<String>,
    /// The revision and state each account was last sent: an acknowledgement counts only for the
    /// step the server last delivered to that account.
    delivered: HashMap<AccountId, (u64, PlacementKind)>,
    step_started_ms: u64,
    /// The phones' join link is stable while the room stands.
    join_token: String,
    room_code: String,
    /// The phase and funding the table was last shown under; a change in either is a new state
    /// of the table, so it moves the revision.
    shown: Option<(TablePhase, FundingState)>,
    /// The scripted failure was for funding: the host's credit stays refused until restored.
    is_funding_blocked: bool,
    /// Another change to the table is in progress (a preview control).
    is_change_in_progress: bool,
    /// The next reads fail as unavailable (at most `MAXIMUM_FAILED_READS`).
    failed_reads: u32,
}

impl Cursor {
    fn new(scenario: PlacementScenario, now_ms: u64) -> Self {
        Self {
            scenario,
            phase: 0,
            step: 0,
            revision: next_revision(),
            seen: HashSet::new(),
            delivered: HashMap::new(),
            step_started_ms: now_ms,
            join_token: fresh_hex(),
            room_code: fresh_room_code(),
            shown: None,
            is_funding_blocked: false,
            is_change_in_progress: false,
            failed_reads: 0,
        }
    }

    fn step(&self) -> Step {
        let phases = phases(self.scenario);
        phases[self.phase][self.step].clone()
    }

    fn moved(&mut self, now_ms: u64) {
        self.revision = next_revision();
        self.seen.clear();
        self.step_started_ms = now_ms;
    }

    /// Entering a step: a scripted funding failure takes the host's credit until it is restored.
    fn entered_step(&mut self) {
        self.is_funding_blocked = matches!(
            self.step().input,
            PlacementInput::Queue {
                end: QueueEnd::NotFunded
            }
        );
    }

    /// Whether an action has anywhere to go: a table with no later phase offers none.
    fn can_act(&self) -> bool {
        self.phase + 1 < phases(self.scenario).len()
    }

    /// An action moves to the next phase, once.
    fn act(&mut self, now_ms: u64) -> bool {
        if !self.can_act() {
            return false;
        }
        self.phase += 1;
        self.step = 0;
        self.moved(now_ms);
        self.entered_step();
        true
    }

    /// Moves along the phase by one step.
    fn advance(&mut self, now_ms: u64) -> bool {
        if self.step + 1 >= phases(self.scenario)[self.phase].len() {
            return false;
        }
        self.step += 1;
        self.moved(now_ms);
        self.entered_step();
        true
    }

    /// The session's phase or the host's funding changed since the table was last shown: what
    /// the page shows (the start flag, the offer, the stop) is a different state, so it gets a
    /// revision of its own. The first read only records what is shown.
    fn notice(&mut self, scope: &TableScope, funding: FundingState, now_ms: u64) {
        let now = (scope.phase, funding);
        if self.shown.is_some_and(|shown| shown != now) {
            self.moved(now_ms);
        }
        self.shown = Some(now);
    }
}

/// Six unambiguous characters of the room-code alphabet from random hex.
fn fresh_room_code() -> String {
    let alphabet: Vec<char> = df_campaign_wire::ROOM_CODE_ALPHABET.chars().collect();
    fresh_hex()
        .as_bytes()
        .chunks(2)
        .take(df_campaign_wire::ROOM_CODE_CHARACTERS)
        .map(|pair| {
            let value = pair
                .iter()
                .fold(0_usize, |sum, digit| sum * 16 + usize::from(digit % 16));
            alphabet[value % alphabet.len()]
        })
        .collect()
}

struct Receipt {
    actor: AccountId,
    action: PlacementAction,
    basis: u64,
    at_ms: u64,
    /// Orders receipts that share a millisecond.
    sequence: u64,
}

#[derive(Default)]
struct State {
    cursors: HashMap<SessionId, Cursor>,
    order: Vec<SessionId>,
    receipts: HashMap<(SessionId, OperationId), Receipt>,
    labels: HashMap<AccountId, String>,
    cohort: Vec<String>,
    auto_ms: u64,
    hold_max_ms: Option<u64>,
    lose: Option<LossPoint>,
    stall_read: bool,
    critical_hook: Option<Box<dyn FnOnce() + Send>>,
    gap_hook: Option<Box<dyn FnOnce() + Send>>,
    after_commit_hook: Option<Box<dyn FnOnce() + Send>>,
    last_session: Option<SessionId>,
    skipped: Vec<String>,
}

impl State {
    fn cursor(&mut self, session: SessionId, now_ms: u64) -> &mut Cursor {
        if !self.cursors.contains_key(&session) {
            if self.order.len() >= MAXIMUM_CURSORS {
                let oldest = self.order.remove(0);
                self.cursors.remove(&oldest);
                self.receipts.retain(|(owner, _), _| *owner != oldest);
            }
            self.order.push(session);
            self.cursors
                .insert(session, Cursor::new(PlacementScenario::Intro, now_ms));
        }
        self.last_session = Some(session);
        self.cursors
            .get_mut(&session)
            .unwrap_or_else(|| unreachable!("the cursor was just inserted"))
    }
}

/// What the preview control reports about one table.
#[derive(Clone, Debug, serde::Serialize)]
pub struct SessionReport {
    pub session: String,
    pub scenario: &'static str,
    pub phase: usize,
    pub step: usize,
    pub revision: u64,
    pub table: &'static str,
    pub start: &'static str,
    pub seen_by: Vec<String>,
}

/// What the preview control reports: every table, the barrier settings and who was skipped.
#[derive(Clone, Debug, serde::Serialize)]
pub struct PlacementReport {
    pub scenarios: Vec<&'static str>,
    pub sessions: Vec<SessionReport>,
    pub cohort: Vec<String>,
    pub auto_ms: u64,
    pub hold_max_ms: u64,
    pub skipped_observers: Vec<String>,
}

/// How an `advance` ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Advance {
    Moved,
    /// The table has no next step in its phase.
    NoNextStep,
    /// These cohort labels have not been shown the current step yet.
    WaitingFor(Vec<String>),
}

pub struct FakePlacement {
    campaigns: Arc<FakeCampaigns>,
    finance: FakeFinance,
    origin: TableOrigin,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
}

impl FakePlacement {
    pub(super) fn new(
        campaigns: Arc<FakeCampaigns>,
        finance: FakeFinance,
        origin: TableOrigin,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            campaigns,
            finance,
            origin,
            clock,
            state: Mutex::new(State::default()),
        }
    }

    /// Names an account (in lower case) for the preview's observer barrier. Only a named account
    /// is waited for: an unnamed one's acknowledgement credits nobody, whatever its display name.
    pub fn label_account(&self, account: AccountId, label: &str) {
        lock(&self.state)
            .labels
            .insert(account, label.to_ascii_lowercase());
    }

    /// Puts the session's table at step zero of `scenario`, under a new revision.
    pub fn set_scenario(&self, session: SessionId, scenario: PlacementScenario) {
        let now_ms = self.clock.now_ms();
        let mut state = lock(&self.state);
        state.cursor(session, now_ms);
        state.cursors.insert(session, Cursor::new(scenario, now_ms));
    }

    /// The session the control means when it names none: the one last read or set.
    pub fn latest_session(&self) -> Option<SessionId> {
        lock(&self.state).last_session
    }

    /// Moves the table one step along its phase. With a cohort set, it waits until every label
    /// was shown the current step, unless `force`.
    pub fn advance(&self, session: SessionId, force: bool) -> Advance {
        let now_ms = self.clock.now_ms();
        let mut state = lock(&self.state);
        let cohort = state.cohort.clone();
        let cursor = state.cursor(session, now_ms);
        let missing: Vec<String> = cohort
            .into_iter()
            .filter(|label| !cursor.seen.contains(label))
            .collect();
        if !force && !missing.is_empty() {
            return Advance::WaitingFor(missing);
        }
        if cursor.advance(now_ms) {
            Advance::Moved
        } else {
            Advance::NoNextStep
        }
    }

    /// The labels the barrier waits for (at most eight).
    pub fn set_cohort(&self, labels: &[String]) {
        lock(&self.state).cohort = labels
            .iter()
            .take(8)
            .map(|label| label.to_ascii_lowercase())
            .collect();
    }

    /// Automatic advance after this many milliseconds (0 turns it off).
    pub fn set_auto_ms(&self, auto_ms: u64) {
        lock(&self.state).auto_ms = auto_ms;
    }

    /// How long the barrier waits for an observer before it moves on without them.
    pub fn set_hold_max_ms(&self, hold_max_ms: u64) {
        lock(&self.state).hold_max_ms = Some(hold_max_ms);
    }

    /// The next `count` reads of the session fail as unavailable (at most 20).
    pub fn fail_reads(&self, session: SessionId, count: u32) {
        let now_ms = self.clock.now_ms();
        lock(&self.state).cursor(session, now_ms).failed_reads = count.min(MAXIMUM_FAILED_READS);
    }

    /// Says another change to the table is in progress (the `IntentOpen` policy case).
    pub fn set_change_in_progress(&self, session: SessionId, is_in_progress: bool) {
        let now_ms = self.clock.now_ms();
        let mut state = lock(&self.state);
        let cursor = state.cursor(session, now_ms);
        cursor.is_change_in_progress = is_in_progress;
        cursor.moved(now_ms);
    }

    /// Restores the host's credit after a scripted `fails_not_funded`, under a new revision.
    pub fn restore_funding(&self, session: SessionId) {
        let now_ms = self.clock.now_ms();
        let mut state = lock(&self.state);
        let cursor = state.cursor(session, now_ms);
        cursor.is_funding_blocked = false;
        cursor.revision = next_revision();
    }

    /// The next action's reply is lost: it never answers, before or after it commits.
    pub fn lose_next_reply(&self, point: LossPoint) {
        lock(&self.state).lose = Some(point);
    }

    /// Runs `hook` once, inside the next action's decision, after it was admitted and before it
    /// is applied: a test's window to try a writer (a delegation change, a consent, a
    /// cancellation) and see that it is held back until the action is done.
    pub fn on_next_commit(&self, hook: impl FnOnce() + Send + 'static) {
        lock(&self.state).critical_hook = Some(Box::new(hook));
    }

    /// Runs `hook` once, inside the next read or action, after the campaign lock is taken and
    /// before the finance lock: a test's window to cancel the session there and see that the
    /// answer never mixes the live phase with the cancelled funding.
    pub fn on_next_lock_gap(&self, hook: impl FnOnce() + Send + 'static) {
        lock(&self.state).gap_hook = Some(Box::new(hook));
    }

    /// Runs `hook` once, right after the next action's commit returned its answer and before the
    /// portal builds the reply, with no lock held: a test's window to demote the actor there and
    /// see that the reply carries no television credential.
    pub fn on_next_commit_done(&self, hook: impl FnOnce() + Send + 'static) {
        lock(&self.state).after_commit_hook = Some(Box::new(hook));
    }

    /// The next read never answers (the portal's read deadline ends it).
    pub fn stall_next_read(&self) {
        lock(&self.state).stall_read = true;
    }

    /// Forgets every receipt older than the lifetime (the tests step a controlled clock).
    pub fn expire_receipts(&self) {
        let now_ms = self.clock.now_ms();
        lock(&self.state)
            .receipts
            .retain(|_, receipt| now_ms.saturating_sub(receipt.at_ms) < RECEIPT_LIFETIME_MS);
    }

    /// Moves every table that waits only for time one step on, when the barrier lets it: after
    /// `auto_ms`, once every cohort label has been shown the current step, or after `hold_max_ms`
    /// with the observers who were not listed in the report.
    pub fn tick(&self) {
        let now_ms = self.clock.now_ms();
        let mut state = lock(&self.state);
        if state.auto_ms == 0 {
            return;
        }
        let auto_ms = state.auto_ms;
        let hold_max_ms = state.hold_max_ms.unwrap_or(DEFAULT_HOLD_MAX_MS);
        let cohort = state.cohort.clone();
        let mut skipped = Vec::new();
        for (session, cursor) in &mut state.cursors {
            let waited = now_ms.saturating_sub(cursor.step_started_ms);
            if waited < auto_ms || !waits_only_for_time(&cursor.step().input) {
                continue;
            }
            let missing: Vec<&String> = cohort
                .iter()
                .filter(|label| !cursor.seen.contains(*label))
                .collect();
            if !missing.is_empty() && waited < hold_max_ms {
                continue;
            }
            if cursor.advance(now_ms) && !missing.is_empty() {
                skipped.push(format!(
                    "{} skipped_observers={}",
                    ids::hex(session.as_bytes()),
                    missing
                        .iter()
                        .map(|label| label.as_str())
                        .collect::<Vec<_>>()
                        .join(",")
                ));
            }
        }
        state.skipped.extend(skipped);
        let overflow = state.skipped.len().saturating_sub(MAXIMUM_SKIPPED_NOTES);
        state.skipped.drain(..overflow);
    }

    /// What the control reports.
    pub fn status(&self) -> PlacementReport {
        let state = lock(&self.state);
        PlacementReport {
            scenarios: PlacementScenario::ALL.map(PlacementScenario::key).to_vec(),
            sessions: state
                .cursors
                .iter()
                .map(|(session, cursor)| {
                    let step = cursor.step();
                    let mut seen_by: Vec<String> = cursor.seen.iter().cloned().collect();
                    seen_by.sort();
                    SessionReport {
                        session: ids::hex(session.as_bytes()),
                        scenario: cursor.scenario.key(),
                        phase: cursor.phase,
                        step: cursor.step,
                        revision: cursor.revision,
                        table: project(&step.input).kind().key(),
                        start: step.start.kind().key(),
                        seen_by,
                    }
                })
                .collect(),
            cohort: state.cohort.clone(),
            auto_ms: state.auto_ms,
            hold_max_ms: state.hold_max_ms.unwrap_or(DEFAULT_HOLD_MAX_MS),
            skipped_observers: state.skipped.clone(),
        }
    }

    /// The host's funding as the table sees it: refused while a scripted funding failure stands.
    fn funding_of(cursor: &Cursor, funding: FundingState) -> FundingState {
        if cursor.is_funding_blocked {
            FundingState::Insufficient
        } else {
            funding
        }
    }

    /// The view of a table; its authority and funding are the ones the caller read in the same
    /// step.
    fn snapshot(
        &self,
        scope: TableScope,
        funding: FundingState,
        session: SessionId,
        cursor: &Cursor,
    ) -> TableSnapshot {
        let step = cursor.step();
        let table = if scope.phase == TablePhase::Ended {
            PlacementView::Stopped {
                reason: StopReason::Ended,
            }
        } else {
            project(&step.input)
        };
        let session_hex = ids::hex(session.as_bytes());
        let make_links = || {
            let join_url = self.origin.url_for(
                &session_hex,
                "/play",
                &format!("k={}&code={}", cursor.join_token, cursor.room_code),
            )?;
            let display_url = if scope.can_manage {
                Some(
                    self.origin
                        .url_for(&session_hex, "/tv", &format!("k={}", fresh_hex()))?,
                )
            } else {
                None
            };
            Some(TableLinks {
                display_url,
                join_url,
                room_code: cursor.room_code.clone(),
            })
        };
        let links = if table.has_links() {
            make_links()
        } else {
            None
        };
        TableSnapshot {
            revision: cursor.revision,
            table,
            start: step.start,
            funding,
            scope,
            change_in_progress: cursor.is_change_in_progress,
            is_simulated: cursor.scenario == PlacementScenario::StartSequence,
            // A table with no later phase has no action to offer, so none is advertised.
            placement_available: cursor.can_act(),
            reports_seen: true,
            links,
        }
    }

    /// One read: the table with the caller's authority and funding, in one step. `None` is a read
    /// that never answers (`stall_next_read`).
    fn read(&self, who: &Actor, session: SessionId) -> PortResult<Option<TableSnapshot>> {
        let now_ms = self.clock.now_ms();
        let mut state = lock(&self.state);
        // Placement, then campaigns, then finance: the same order everywhere, and every writer of
        // the three takes its own lock alone, so nothing changes between the reads and the answer.
        self.campaigns.run(|campaigns, _, _| {
            if let Some(hook) = state.gap_hook.take() {
                hook();
            }
            self.finance.with_host_funding(session, |funding| {
                // Finance is locked now, so no cancellation can finish from here: one that
                // landed since the campaign lock was taken is drained, and the phase and the
                // funding are read together.
                self.campaigns.drain_ended(campaigns);
                let scope = campaigns.table_scope(who, session)?;
                self.read_in(&mut state, who, scope, funding, session, now_ms)
            })
        })
    }

    fn read_in(
        &self,
        state: &mut State,
        who: &Actor,
        scope: TableScope,
        funding: FundingState,
        session: SessionId,
        now_ms: u64,
    ) -> PortResult<Option<TableSnapshot>> {
        if state.stall_read {
            state.stall_read = false;
            return Ok(None);
        }
        let cursor = state.cursor(session, now_ms);
        if cursor.failed_reads > 0 {
            cursor.failed_reads -= 1;
            return Err(PortError::Unavailable);
        }
        cursor.notice(&scope, funding, now_ms);
        let funding = Self::funding_of(cursor, funding);
        let snapshot = self.snapshot(scope, funding, session, cursor);
        cursor
            .delivered
            .insert(who.account, (snapshot.revision, snapshot.table.kind()));
        Ok(Some(snapshot))
    }

    /// Decides and applies one action in one step under the state lock, with the caller's
    /// authority and the host's funding read inside it, and with no await.
    fn commit(
        &self,
        who: &Actor,
        session: SessionId,
        operation: OperationId,
        revision: u64,
        action: PlacementAction,
    ) -> PortResult<Committed> {
        let now_ms = self.clock.now_ms();
        let mut state = lock(&self.state);
        self.campaigns.run(|campaigns, _, _| {
            if let Some(hook) = state.gap_hook.take() {
                hook();
            }
            self.finance.with_host_funding(session, |funding| {
                self.campaigns.drain_ended(campaigns);
                let scope = campaigns.table_scope(who, session)?;
                let command = Command {
                    who,
                    session,
                    operation,
                    revision,
                    action,
                };
                self.commit_in(&mut state, scope, funding, &command, now_ms)
            })
        })
    }

    fn commit_in(
        &self,
        state: &mut State,
        scope: TableScope,
        base_funding: FundingState,
        command: &Command<'_>,
        now_ms: u64,
    ) -> PortResult<Committed> {
        let Command {
            who,
            session,
            operation,
            revision,
            action,
        } = *command;
        // Authority first, replay or not: a person who can no longer manage the table learns
        // nothing about an earlier operation and is refused as they are now.
        if !scope.can_manage {
            return Err(PortError::NOT_MANAGER);
        }
        state
            .receipts
            .retain(|_, receipt| now_ms.saturating_sub(receipt.at_ms) < RECEIPT_LIFETIME_MS);
        let funding = {
            let cursor = state.cursor(session, now_ms);
            cursor.notice(&scope, base_funding, now_ms);
            Self::funding_of(cursor, base_funding)
        };
        if let Some(receipt) = state.receipts.get(&(session, operation)) {
            let same = receipt.actor == who.account
                && receipt.action == action
                && receipt.basis == revision;
            if !same {
                return Err(PortError::OPERATION_REUSED);
            }
            let cursor = state.cursor(session, now_ms);
            return Ok(Committed::Done(
                self.snapshot(scope, funding, session, cursor),
                false,
            ));
        }
        if state.lose == Some(LossPoint::BeforeCommit) {
            state.lose = None;
            return Ok(Committed::LostBeforeCommit);
        }
        let critical_hook = state.critical_hook.take();
        let cursor = state.cursor(session, now_ms);
        let current = self.snapshot(scope.clone(), funding, session, cursor);
        let decided = offer(&OfferInput {
            table: &current.table,
            can_manage: scope.can_manage,
            funding,
            change_in_progress: current.change_in_progress,
            phase_needs_funding: scope.phase.needs_funding(),
            placement_available: current.placement_available,
        });
        if revision != cursor.revision {
            return Err(PortError::STALE_REVISION);
        }
        if decided.action != Some(action) {
            return Err(decided
                .denial
                .map_or(PortError::NOT_OPENABLE, PortError::from_denial));
        }
        if let Some(hook) = critical_hook {
            // The tests' window to try a writer while the decision stands (it must be held back).
            hook();
        }
        if !cursor.act(now_ms) {
            return Err(PortError::NOT_OPENABLE);
        }
        let snapshot = self.snapshot(scope, funding, session, cursor);
        let session_receipts = state
            .receipts
            .keys()
            .filter(|(owner, _)| *owner == session)
            .count();
        if session_receipts >= MAXIMUM_RECEIPTS
            && let Some(oldest) = state
                .receipts
                .iter()
                .filter(|((owner, _), _)| *owner == session)
                .min_by_key(|(_, receipt)| receipt.sequence)
                .map(|(key, _)| *key)
        {
            state.receipts.remove(&oldest);
        }
        state.receipts.insert(
            (session, operation),
            Receipt {
                actor: who.account,
                action,
                basis: revision,
                at_ms: now_ms,
                sequence: next_revision(),
            },
        );
        let lose_after = state.lose == Some(LossPoint::AfterCommit);
        if lose_after {
            state.lose = None;
        }
        Ok(Committed::Done(snapshot, lose_after))
    }

    async fn act(
        &self,
        who: &Actor,
        session: SessionId,
        operation: OperationId,
        revision: u64,
        action: PlacementAction,
    ) -> PortResult<TableSnapshot> {
        match self.commit(who, session, operation, revision, action)? {
            Committed::Done(snapshot, false) => {
                let hook = {
                    let mut state = lock(&self.state);
                    if let Some(cursor) = state.cursors.get_mut(&session) {
                        cursor
                            .delivered
                            .insert(who.account, (snapshot.revision, snapshot.table.kind()));
                    }
                    state.after_commit_hook.take()
                };
                if let Some(hook) = hook {
                    hook();
                }
                Ok(snapshot)
            }
            Committed::Done(_, true) | Committed::LostBeforeCommit => std::future::pending().await,
        }
    }
}

/// One action asked of one table.
#[derive(Clone, Copy)]
struct Command<'a> {
    who: &'a Actor,
    session: SessionId,
    operation: OperationId,
    revision: u64,
    action: PlacementAction,
}

/// What the commit decided: the answer, and whether the preview loses the reply (after the commit
/// or, for `LostBeforeCommit`, before anything happened).
enum Committed {
    Done(TableSnapshot, bool),
    LostBeforeCommit,
}

/// Whether the step moves on by itself: a start in progress, never one that needs a person.
fn waits_only_for_time(input: &PlacementInput) -> bool {
    matches!(
        input,
        PlacementInput::Queued { .. } | PlacementInput::Stage { .. } | PlacementInput::Ready
    )
}

impl TablePlacement for FakePlacement {
    async fn table(&self, who: &Actor, session: SessionId) -> PortResult<TableSnapshot> {
        match self.read(who, session)? {
            Some(snapshot) => Ok(snapshot),
            None => std::future::pending().await,
        }
    }

    async fn open_table(
        &self,
        who: &Actor,
        session: SessionId,
        operation: OperationId,
        revision: u64,
    ) -> PortResult<TableSnapshot> {
        self.act(
            who,
            session,
            operation,
            revision,
            PlacementAction::OpenTable,
        )
        .await
    }

    async fn restart_table(
        &self,
        who: &Actor,
        session: SessionId,
        operation: OperationId,
        revision: u64,
    ) -> PortResult<TableSnapshot> {
        self.act(
            who,
            session,
            operation,
            revision,
            PlacementAction::RestartTable,
        )
        .await
    }

    fn observes_display(&self) -> bool {
        true
    }

    async fn acknowledge(
        &self,
        who: &Actor,
        session: SessionId,
        revision: u64,
        step: PlacementKind,
    ) -> PortResult<()> {
        // Membership first: a stranger is a missing session, and credits nothing.
        self.campaigns
            .run(|campaigns, _, _| campaigns.table_scope(who, session).map(|_| ()))?;
        let mut state = lock(&self.state);
        // Only an account the preview labelled can be waited for, and only for the step last sent
        // to that account: a name that happens to match a label, or a step never delivered to
        // this account, credits nobody.
        let Some(label) = state.labels.get(&who.account).cloned() else {
            return Ok(());
        };
        if let Some(cursor) = state.cursors.get_mut(&session)
            && cursor.revision == revision
            && cursor.delivered.get(&who.account) == Some(&(revision, step))
        {
            cursor.seen.insert(label);
        }
        Ok(())
    }
}
