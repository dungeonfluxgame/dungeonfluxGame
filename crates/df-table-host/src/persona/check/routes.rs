//! The check routes: `POST /dev/persona/check/judge` (the judge's typed answer),
//! `POST /dev/persona/check/run` (the judge, the call, the roll, the card and the result) and
//! `POST /dev/persona/check/abandon` (a roll its player has not made is given up).
//!
//! Each answers a `DevReply` of its value or a typed [`CheckRouteError`] with one
//! `PERSONA refused verb=check error=<key>` audit line. A run is a paid sequence (model calls and
//! the table's time), so it runs on a task of its own that the handler waits for. The dice are the
//! host's recording dice over system entropy (`RecordedDice::from_system_entropy`): a run is never
//! seeded in the host, and a test passes its own entropy.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::response::Response;
use axum::routing::post;

use super::flow::{InfluenceLockouts, RunClock, rolling_seat, run_check};
use super::judge::judge_check;
use super::limits::{LINE_BUDGET_MS, MAXIMUM_REMEMBERED_FLOURISHES, ROLL_WATCH_MS};
use super::pending::PendingRolls;
use super::request::{
    CheckAbandonRequest, CheckAbandoned, CheckJudgeRequest, CheckRouteError, CheckRunRequest,
    CheckTest,
};
use crate::adapters::{ActionBook, DfRulesOwner, RecordedDice, RulesCheckKit, SeatRoster};
use crate::blocking::run_owned;
use crate::dev_http::{parse_body, reply};
use crate::persona::routes::PersonaRoutes;
use crate::speech::Speech;
use crate::state::AppState;
use crate::text::TextRuntime;

/// The addresses of the check routes.
pub(in crate::persona) mod path {
    /// Asks the check judge whether a roll is called (POST a `CheckJudgeRequest`).
    pub const PERSONA_CHECK_JUDGE: &str = "/dev/persona/check/judge";
    /// Judges, calls, rolls, shows and reads one check (POST a `CheckRunRequest`).
    pub const PERSONA_CHECK_RUN: &str = "/dev/persona/check/run";
    /// Gives up the roll waiting for a character's player (POST a `CheckAbandonRequest`).
    pub const PERSONA_CHECK_ABANDON: &str = "/dev/persona/check/abandon";
}

/// What the check routes work with: the persona routes (the host, the text surface, the speech
/// service and the dungeon master's box) and the kit that draws and resolves a roll.
pub(crate) struct CheckRoutes {
    pub(super) persona: Arc<PersonaRoutes>,
    pub(super) kit: RulesCheckKit,
    /// How long a line of the dungeon master may take before it is said as its numbers alone.
    pub(super) line_budget: Duration,
    /// The last flourishes the dungeon master said, oldest first, so the next does not repeat them.
    said: Mutex<VecDeque<String>>,
    /// The table's turn: one check runs at a time (its card, its lines and its clearing), whoever
    /// asked for it, the runner or a seat.
    table: tokio::sync::Mutex<()>,
    /// The tests each character rolled from a seat at each place, by (character, place): the
    /// judge is told them, so a check is not rolled again until something changes.
    seat_checked: Mutex<SeatChecked>,
    /// Per-`(character, target, topic)` 24-hour Influence retry lockouts (SRD 5.2.1 p. 184).
    influence_lockouts: Mutex<InfluenceLockouts>,
    /// Optional monotonic offset added to wall-clock seconds for deterministic clock advancement
    /// in tests.
    game_clock_offset_secs: AtomicU64,
    /// The roll a seated hero's player is asked to make now.
    pub(super) pending: PendingRolls,
    /// How often a waiting roll looks at whether its seat still plays the hero and its player is
    /// still in the game. The wait has no deadline: the host never rolls for the player.
    pub(super) roll_watch: Duration,
}

/// The tests rolled from a seat, by (character, place).
type SeatChecked = BTreeMap<(String, Option<String>), Vec<CheckTest>>;

impl CheckRoutes {
    pub(super) fn new(
        persona: Arc<PersonaRoutes>,
        kit: RulesCheckKit,
        line_budget: Duration,
    ) -> Self {
        Self {
            persona,
            kit,
            line_budget,
            said: Mutex::new(VecDeque::new()),
            table: tokio::sync::Mutex::new(()),
            seat_checked: Mutex::new(BTreeMap::new()),
            influence_lockouts: Mutex::new(InfluenceLockouts::default()),
            game_clock_offset_secs: AtomicU64::new(0),
            pending: PendingRolls::default(),
            roll_watch: Duration::from_millis(ROLL_WATCH_MS),
        }
    }

    /// Runs `f` against the shared Influence retry lockout table.
    pub(super) fn with_influence_lockouts<R>(
        &self,
        f: impl FnOnce(&mut InfluenceLockouts) -> R,
    ) -> R {
        let mut guard = self
            .influence_lockouts
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        f(&mut guard)
    }

    /// Current game-clock seconds used for Influence 24-hour lockout enforcement.
    pub(super) fn now_game_secs(&self) -> u64 {
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        wall.saturating_add(self.game_clock_offset_secs.load(Ordering::Relaxed))
    }

    #[cfg(test)]
    pub(super) fn advance_game_secs(&self, secs: u64) {
        self.game_clock_offset_secs
            .fetch_add(secs, Ordering::Relaxed);
    }

    /// Waits for the table's turn; the check runs while the guard is held.
    pub(super) async fn table_turn(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.table.lock().await
    }

    /// The tests `character` rolled from a seat at `place`.
    pub(super) fn seat_checked(&self, character: &str, place: Option<&str>) -> Vec<CheckTest> {
        self.seat_checked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(character.to_owned(), place.map(str::to_owned)))
            .cloned()
            .unwrap_or_default()
    }

    /// Keeps `test` as rolled from a seat by `character` at `place`.
    pub(super) fn keep_seat_checked(&self, character: &str, place: Option<&str>, test: CheckTest) {
        self.seat_checked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry((character.to_owned(), place.map(str::to_owned)))
            .or_default()
            .push(test);
    }

    /// The flourishes said last, oldest first.
    pub(super) fn said_before(&self) -> Vec<String> {
        self.said
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    /// Keeps `flourish` among the last said; the oldest is forgotten past
    /// `MAXIMUM_REMEMBERED_FLOURISHES`. A line said without a flourish is not kept.
    pub(super) fn remember(&self, flourish: String) {
        if flourish.is_empty() {
            return;
        }
        let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        said.push_back(flourish);
        while said.len() > MAXIMUM_REMEMBERED_FLOURISHES {
            said.pop_front();
        }
    }
}

fn refused<T>(app: &AppState, result: &Result<T, CheckRouteError>) {
    if let Err(error) = result {
        app.record_line(format!("PERSONA refused verb=check error={}", error.key()));
    }
}

async fn post_judge(State(routes): State<Arc<CheckRoutes>>, bytes: Bytes) -> Response {
    let result = match parse_body::<CheckJudgeRequest>(&bytes) {
        Ok(request) => {
            let owned = Arc::clone(&routes);
            run_owned(
                async move { judge_check(&owned.persona.app, &owned.persona.text, &request).await },
                CheckRouteError::Stopped,
            )
            .await
        }
        Err(error) => Err(CheckRouteError::InvalidBody(error)),
    };
    refused(&routes.persona.app, &result);
    reply(result)
}

async fn post_run(State(routes): State<Arc<CheckRoutes>>, bytes: Bytes) -> Response {
    let result = match parse_body::<CheckRunRequest>(&bytes) {
        Ok(request) => {
            let owned = Arc::clone(&routes);
            run_owned(
                async move {
                    let _turn = owned.table_turn().await;
                    run_check(&owned, &RunClock::start(), &request).await
                },
                CheckRouteError::Stopped,
            )
            .await
        }
        Err(error) => Err(CheckRouteError::InvalidBody(error)),
    };
    refused(&routes.persona.app, &result);
    reply(result)
}

/// Whoever asked for a check gave up on its roll: the roll waiting for the seat that plays the
/// character is taken off it (the phone's Roll card goes), and the run waiting for it ends
/// unrolled (`CHECK cleared .. reason=abandoned`). The host never rolls for the player.
async fn post_abandon(State(routes): State<Arc<CheckRoutes>>, bytes: Bytes) -> Response {
    let result = match parse_body::<CheckAbandonRequest>(&bytes) {
        Ok(request) => {
            let seated = rolling_seat(&routes.persona.app, &request.character).await;
            Ok(CheckAbandoned {
                abandoned: seated.is_some_and(|(seat, _)| routes.pending.abandon(seat)),
            })
        }
        Err(error) => Err(CheckRouteError::InvalidBody(error)),
    };
    refused(&routes.persona.app, &result);
    reply(result)
}

fn build_check_routes(persona: Arc<PersonaRoutes>, dice: Arc<RecordedDice>) -> Arc<CheckRoutes> {
    let rules = Arc::new(DfRulesOwner::new(
        SeatRoster::default(),
        ActionBook::default(),
    ));
    Arc::new(CheckRoutes::new(
        persona,
        RulesCheckKit::new(rules, dice),
        Duration::from_millis(LINE_BUDGET_MS),
    ))
}

/// Initializes and installs the check roll runner on `app` (`AppState::set_check_rolls`) using
/// system entropy (`RecordedDice::from_system_entropy`), so seat rolls and DM-called checks work
/// in production and standalone sessions without dev routes.
pub(crate) fn init_check_rolls(
    app: &Arc<AppState>,
    text: Arc<TextRuntime>,
    speech: Option<Arc<Speech>>,
) {
    let speech = speech
        .map(|shared| (*shared).clone())
        .or_else(|| app.speech().cloned())
        .unwrap_or_else(|| Speech::from_environment(Arc::clone(app)).with_text(Arc::clone(&text)));
    let persona = Arc::new(PersonaRoutes {
        app: Arc::clone(app),
        text,
        speech,
    });
    let routes = build_check_routes(persona, Arc::new(RecordedDice::from_system_entropy()));
    app.set_check_rolls(routes);
}

/// The check routes over the persona routes, rolling on `dice`.
pub(in crate::persona) fn router_over(
    persona: Arc<PersonaRoutes>,
    dice: Arc<RecordedDice>,
) -> Router {
    let app = Arc::clone(&persona.app);
    let routes = build_check_routes(persona, dice);
    // A seat's roll reaches the same runner from either listener (`seat_roll`).
    app.set_check_rolls(Arc::clone(&routes));
    Router::new()
        .route(path::PERSONA_CHECK_JUDGE, post(post_judge))
        .route(path::PERSONA_CHECK_RUN, post(post_run))
        .route(path::PERSONA_CHECK_ABANDON, post(post_abandon))
        .with_state(routes)
}
