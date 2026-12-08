//! The battle on its owner thread: starts it through `turns.lua`, advances it, applies saved files
//! and builds the snapshot. Script failures are kept for the snapshot and logged once each.
use crate::{
    BattleError,
    checkpoint::BattleCheckpoint,
    engine::Engine,
    grid::BattleGrid,
    host_api::write_line,
    limits::MAXIMUM_TICKS_PER_STEP,
    snapshot::{self, BattleSnapshot, GridSnapshot, ReloadStatus, STATE_RESOURCE, TURN_RESOURCE},
    trace::{DiceRoll, TickTrace},
    watch::SourceWatch,
};
use countersplat_ecs::Value;
use serde_json::json;
use std::{path::Path, sync::Arc};

/// The `battle.state` phase after which ticks do nothing.
const ENDED_PHASE: &str = "ended";

pub(crate) struct Battle {
    engine: Engine,
    watch: SourceWatch,
    grid: GridSnapshot,
    is_started: bool,
    reload_count: u64,
    /// Files whose last save failed to load, oldest first, with the error.
    reload_errors: Vec<(String, String)>,
    script_error: Option<String>,
}

impl Battle {
    /// A VM and world over `root`, already started unless a script failed (see `script_error`).
    pub(crate) fn new(
        root: &Path,
        seed: u64,
        grid: Arc<dyn BattleGrid>,
        reset_resources: Vec<(&'static str, Value)>,
    ) -> Result<Self, BattleError> {
        let grid_snapshot = GridSnapshot::of(grid.as_ref());
        let engine = Engine::new(root, seed, grid, reset_resources)
            .map_err(|message| BattleError::Start { message })?;
        let mut battle = Self {
            engine,
            watch: SourceWatch::new(root),
            grid: grid_snapshot,
            is_started: false,
            reload_count: 0,
            reload_errors: Vec::new(),
            script_error: None,
        };
        // A failed start is already in `script_error`; the next tick tries again.
        let _ = battle.ensure_started();
        Ok(battle)
    }

    /// The revision of the scripts and data as the last look at the files found them.
    pub(crate) fn script_revision(&mut self) -> String {
        self.watch.revision().to_owned()
    }

    /// Reloads every file saved since the last look.
    pub(crate) fn apply_saved_files(&mut self) {
        for file in self.watch.changed_files() {
            let outcome = self.engine.reload_file(&file);
            self.reload_errors.retain(|(failed, _)| failed != &file);
            let fields = match &outcome {
                Ok(modules) => {
                    self.reload_count += 1;
                    json!({ "file": file, "ok": true, "modules": modules })
                }
                Err(error) => {
                    self.reload_errors.push((file.clone(), error.clone()));
                    json!({ "file": file, "ok": false, "error": error })
                }
            };
            write_line("script reloaded", &fields);
        }
    }

    /// One `turns.tick()`; nothing once the battle has ended.
    pub(crate) fn tick(&mut self) -> Result<(), BattleError> {
        self.advance().map(|_| ())
    }

    /// One tick traced for a replay, given `recorded` dice to hand out before the seed's. A script
    /// error is in the trace, not returned: what the tick changed before it stays.
    pub(crate) fn traced_tick(&mut self, recorded: Vec<DiceRoll>) -> TickTrace {
        self.engine.state().tape.borrow_mut().begin(recorded);
        let outcome = self.advance();
        let mut trace = self.engine.state().tape.borrow_mut().finish();
        match outcome {
            Ok(ran) => trace.ran = ran,
            Err(error) => {
                trace.ran = true;
                trace.error = Some(match error {
                    BattleError::Script { message } => message,
                    other => other.to_string(),
                });
            }
        }
        trace.turn = self
            .engine
            .state()
            .world
            .borrow()
            .get_dynamic_resource(TURN_RESOURCE)
            .cloned();
        trace.phase = self
            .resource_field(STATE_RESOURCE, "phase")
            .as_ref()
            .and_then(Value::as_str)
            .map(str::to_owned);
        trace
    }

    pub(crate) fn checkpoint(&self) -> BattleCheckpoint {
        self.engine.checkpoint(self.is_started)
    }

    /// Goes back (or forward) to `saved`; the standing script error is cleared.
    pub(crate) fn restore(&mut self, saved: &BattleCheckpoint) -> Result<(), BattleError> {
        self.engine
            .restore(saved)
            .map_err(|message| BattleError::Checkpoint { message })?;
        self.is_started = saved.started();
        self.script_error = None;
        Ok(())
    }

    /// One tick; whether it ran (it does nothing once the battle has ended).
    fn advance(&mut self) -> Result<bool, BattleError> {
        self.ensure_started()?;
        if self.has_ended() {
            return Ok(false);
        }
        let outcome = self.engine.tick();
        self.note_script_outcome("tick_failed", outcome)?;
        Ok(true)
    }

    /// Ticks until the active combatant changes or the battle ends.
    pub(crate) fn step(&mut self) -> Result<(), BattleError> {
        self.ensure_started()?;
        let active = self.active_combatant();
        for _ in 0..MAXIMUM_TICKS_PER_STEP {
            if self.has_ended() {
                return Ok(());
            }
            self.tick()?;
            if self.active_combatant() != active {
                return Ok(());
            }
        }
        Err(BattleError::TurnDidNotEnd {
            ticks: MAXIMUM_TICKS_PER_STEP,
        })
    }

    /// The same seed and encounter from the beginning, with the code as it is now.
    pub(crate) fn reset(&mut self) -> Result<(), BattleError> {
        self.engine.reset_world();
        self.is_started = false;
        self.script_error = None;
        write_line("script reset", &json!({}));
        self.ensure_started()
    }

    pub(crate) fn snapshot(&self) -> BattleSnapshot {
        let state = self.engine.state();
        let world = state.world.borrow();
        BattleSnapshot {
            grid: self.grid.clone(),
            combatants: snapshot::combatants(&world),
            turn: world.get_dynamic_resource(TURN_RESOURCE).cloned(),
            state: world.get_dynamic_resource(STATE_RESOURCE).cloned(),
            feed: state.feed.borrow().events(),
            reload: ReloadStatus {
                count: self.reload_count,
                error: self.reload_errors.last().map(|(_, error)| error.clone()),
            },
            script_error: self.script_error.clone(),
        }
    }

    pub(crate) fn resource(&self, name: &str) -> Option<Value> {
        self.engine
            .state()
            .world
            .borrow()
            .get_dynamic_resource(name)
            .cloned()
    }

    pub(crate) fn set_resource(&self, name: &str, value: Value) {
        self.engine
            .state()
            .world
            .borrow_mut()
            .set_dynamic_resource(name, value);
    }

    fn ensure_started(&mut self) -> Result<(), BattleError> {
        if self.is_started {
            return Ok(());
        }
        let outcome = self.engine.start();
        self.is_started = outcome.is_ok();
        if self.is_started {
            write_line("script started", &json!({}));
        }
        self.note_script_outcome("start_failed", outcome)
    }

    fn note_script_outcome(
        &mut self,
        failure_kind: &str,
        outcome: Result<(), String>,
    ) -> Result<(), BattleError> {
        match outcome {
            Ok(()) => {
                self.script_error = None;
                Ok(())
            }
            Err(message) => {
                if self.script_error.as_ref() != Some(&message) {
                    write_line(
                        &format!("script {failure_kind}"),
                        &json!({ "error": message }),
                    );
                }
                self.script_error = Some(message.clone());
                Err(BattleError::Script { message })
            }
        }
    }

    fn has_ended(&self) -> bool {
        self.resource_field(STATE_RESOURCE, "phase")
            .as_ref()
            .and_then(Value::as_str)
            == Some(ENDED_PHASE)
    }

    fn active_combatant(&self) -> Option<Value> {
        self.resource_field(TURN_RESOURCE, "active")
    }

    fn resource_field(&self, resource: &str, field: &str) -> Option<Value> {
        let world = self.engine.state().world.borrow();
        world.get_dynamic_resource(resource)?.get(field).cloned()
    }
}
