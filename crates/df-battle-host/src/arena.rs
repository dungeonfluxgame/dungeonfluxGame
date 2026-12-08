//! One level's running battle: the Lua runtime (`df_battle_script::BattleRuntime`), its paced
//! ticks and their pause. The runtime's calls block on its owner thread, so they run on tokio's
//! blocking pool; the paced loop is a task that ends when the arena is dropped.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use df_battle_script::{BattleConfig, BattleError, BattleRuntime, BattleSnapshot};
use df_battlefield::wire::DataFailureView;

use crate::feed::SliceFailures;

fn record(line: String) {
    df_observe::record_audit_line("BATTLE", line);
}

/// Why an arena call failed.
#[derive(Debug)]
pub enum ArenaError {
    Runtime(BattleError),
    /// The blocking task running the call stopped before it answered.
    Interrupted,
}

impl std::fmt::Display for ArenaError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Runtime(error) => write!(formatter, "{error}"),
            Self::Interrupted => formatter.write_str("the battle call was interrupted"),
        }
    }
}

impl std::error::Error for ArenaError {}

/// A level's battle and its pace.
pub struct Arena {
    level: String,
    runtime: Arc<BattleRuntime>,
    paused: AtomicBool,
    tick: Duration,
    /// The last tick error logged, so a standing error is logged once, not every tick.
    last_tick_error: Mutex<Option<String>>,
    /// The hero sheets the battle started with.
    party: Vec<serde_json::Value>,
    /// The data files that failed to load and still stand.
    slice_failures: Mutex<SliceFailures>,
}

impl Arena {
    /// Starts the battle `config` describes and its paced ticks, one every `tick`.
    pub async fn start(
        level: String,
        config: BattleConfig,
        tick: Duration,
    ) -> Result<Arc<Self>, ArenaError> {
        let party = config.party.clone();
        let runtime = tokio::task::spawn_blocking(move || BattleRuntime::new(config))
            .await
            .map_err(|_| ArenaError::Interrupted)?
            .map_err(ArenaError::Runtime)?;
        let arena = Arc::new(Self {
            level,
            runtime: Arc::new(runtime),
            paused: AtomicBool::new(false),
            tick,
            last_tick_error: Mutex::new(None),
            slice_failures: Mutex::new(SliceFailures::default()),
            party,
        });
        tokio::spawn(paced_ticks(Arc::downgrade(&arena), tick));
        Ok(arena)
    }

    pub fn level(&self) -> &str {
        &self.level
    }

    /// The hero sheets the battle started with.
    pub fn party(&self) -> &[serde_json::Value] {
        &self.party
    }

    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    /// Pauses or resumes the paced ticks; `None` toggles. Returns whether they are paused now.
    pub fn set_paused(&self, paused: Option<bool>) -> bool {
        let now = paused.unwrap_or(!self.paused());
        self.paused.store(now, Ordering::Relaxed);
        now
    }

    pub fn tick_ms(&self) -> u32 {
        u32::try_from(self.tick.as_millis()).unwrap_or(u32::MAX)
    }

    pub async fn snapshot(&self) -> Result<BattleSnapshot, ArenaError> {
        self.call(|runtime| runtime.snapshot()).await
    }

    /// Plays one whole turn now.
    pub async fn step(&self) -> Result<(), ArenaError> {
        self.call(|runtime| runtime.step()).await
    }

    /// Starts the battle again from its seed.
    pub async fn reset(&self) -> Result<(), ArenaError> {
        self.call(|runtime| runtime.reset()).await?;
        *self
            .slice_failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = SliceFailures::default();
        Ok(())
    }

    /// The data files that failed to load and still stand, after reading `snapshot`.
    pub fn data_failures(&self, snapshot: &BattleSnapshot) -> Vec<DataFailureView> {
        self.slice_failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .update(snapshot)
    }

    async fn call<T: Send + 'static>(
        &self,
        work: impl FnOnce(&BattleRuntime) -> Result<T, BattleError> + Send + 'static,
    ) -> Result<T, ArenaError> {
        let runtime = Arc::clone(&self.runtime);
        tokio::task::spawn_blocking(move || work(&runtime))
            .await
            .map_err(|_| ArenaError::Interrupted)?
            .map_err(ArenaError::Runtime)
    }

    /// Logs a tick's outcome when it differs from the last one logged.
    fn note_tick(&self, outcome: Result<(), ArenaError>) {
        let error = outcome.err().map(|error| error.to_string());
        let mut last = self
            .last_tick_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *last == error {
            return;
        }
        match &error {
            Some(error) => record(format!(
                "BATTLE tick_failed level={} error={error:?}",
                self.level
            )),
            None => record(format!("BATTLE tick_recovered level={}", self.level)),
        }
        *last = error;
    }
}

/// One tick every `tick` while the arena lives and is not paused.
async fn paced_ticks(arena: Weak<Arena>, tick: Duration) {
    let mut pace = tokio::time::interval(tick);
    pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        pace.tick().await;
        let Some(arena) = arena.upgrade() else {
            return;
        };
        if arena.paused() {
            continue;
        }
        let outcome = arena.call(|runtime| runtime.tick()).await;
        arena.note_tick(outcome);
    }
}
