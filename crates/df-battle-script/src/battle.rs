//! The battle on its owner thread: starts it through `turns.lua`, advances it, applies saved files
//! and builds the snapshot. Script failures are kept for the snapshot and logged once each.
//!
//! While a phone plays a hero, each tick is held: a draw that hero's phone must roll undoes the
//! whole tick and waits in `battle.hand.draw_waiting` until the host writes `rolled[id]`; the
//! tick is then played again from the same dice, so it draws the faces it would have drawn.
use std::{path::Path, sync::Arc, time::Instant};

use serde_json::{Map, json};

use countersplat_ecs::Value;

use crate::{
    BattleError,
    checkpoint::BattleCheckpoint,
    engine::{Engine, ReloadFailure},
    grid::BattleGrid,
    host_api::{HAND_RESOURCE, HeldTick, PendingDraw, write_line},
    limits::MAXIMUM_TICKS_PER_STEP,
    motion::BattleMotions,
    snapshot::{self, BattleSnapshot, GridSnapshot, ReloadStatus, STATE_RESOURCE, TURN_RESOURCE},
    sync::{HeroBattleState, apply_hero_states_to_world},
    trace::{DiceRoll, TickTrace},
    watch::SourceWatch,
};

/// The `battle.state` phase after which ticks do nothing.
const ENDED_PHASE: &str = "ended";

pub(crate) struct Battle {
    engine: Engine,
    watch: SourceWatch,
    grid: GridSnapshot,
    is_started: bool,
    reload_count: u64,
    /// Files whose last save failed, oldest first, with why. The snapshot shows the oldest.
    reload_errors: Vec<(String, ReloadFailure)>,
    script_error: Option<String>,
}

impl Battle {
    /// A VM and world over `root`, already started unless a script failed (see `script_error`).
    pub(crate) fn new(
        root: &Path,
        seed: u64,
        grid: Arc<dyn BattleGrid>,
        reset_resources: Vec<(&'static str, Value)>,
        motions: Option<BattleMotions>,
    ) -> Result<Self, BattleError> {
        let grid_snapshot = GridSnapshot::of(grid.as_ref());
        let engine = Engine::new(root, seed, grid, reset_resources, motions)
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

    /// Reloads every file saved or deleted since the last look. A reload counts when it reloaded
    /// a module: a file no module came from (a test, a scene) changes nothing that runs.
    pub(crate) fn apply_saved_files(&mut self) {
        for file in self.watch.changed_files() {
            let outcome = self.engine.reload_file(&file);
            self.reload_errors.retain(|(failed, _)| failed != &file);
            let fields = match &outcome {
                Ok(modules) => {
                    // A fully good reload of a module ran the reload hook again: a hook failure is
                    // resolved. A file that did not load stays until it loads cleanly.
                    let counted = *modules > 0;
                    if counted {
                        self.reload_count += 1;
                        self.reload_errors
                            .retain(|(_, failure)| matches!(failure, ReloadFailure::NotLoaded(_)));
                    }
                    json!({ "file": file, "ok": true, "modules": modules, "counted": counted })
                }
                Err(failure) => {
                    self.reload_errors.push((file.clone(), failure.clone()));
                    json!({ "file": file, "ok": false, "error": failure.message() })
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

    /// One tick; whether it ran. It does nothing once the battle has ended or while a draw waits
    /// for a phone; it is held while a phone plays a hero.
    fn advance(&mut self) -> Result<bool, BattleError> {
        self.ensure_started()?;
        if self.has_ended() {
            return Ok(false);
        }
        let (plays, waiting) = {
            let world = self.engine.state().world.borrow();
            let hand = world.get_dynamic_resource(HAND_RESOURCE);
            (plays_a_hero(hand), draw_waits(hand))
        };
        if !plays {
            let outcome = self.engine.tick();
            self.note_script_outcome("tick_failed", outcome)?;
            return Ok(true);
        }
        if waiting {
            return Ok(false);
        }
        self.held_tick()
    }

    /// A tick from a checkpoint with its log lines held. When a phone must roll a draw, all the
    /// tick did is undone (world, dice, draws, feed and its lines), the draw is published as
    /// `battle.hand.draw_waiting` with a new stamp and logged as `BATTLE draw waiting`, and the
    /// tick did not run. Otherwise its lines are written and the hand's `rolled` and
    /// `draw_waiting` are cleared.
    fn held_tick(&mut self) -> Result<bool, BattleError> {
        let started = Instant::now();
        let before = self.checkpoint();
        let checkpoint_us = started.elapsed().as_micros();
        *self.engine.state().held.borrow_mut() = Some(HeldTick::default());
        let outcome = self.engine.tick();
        let held = self
            .engine
            .state()
            .held
            .borrow_mut()
            .take()
            .unwrap_or_default();
        if let Some(draw) = held.pending {
            self.restore(&before)?;
            let stamp = self.publish_draw(&draw);
            write_line(
                "draw waiting",
                &json!({
                    "who": draw.who,
                    "kind": draw.kind,
                    "count": draw.count,
                    "sides": draw.sides,
                    "stamp": stamp,
                    "checkpoint_us": u64::try_from(checkpoint_us).unwrap_or(u64::MAX),
                    "undo_us": u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
                }),
            );
            return Ok(false);
        }
        for line in held.lines {
            df_observe::record_audit_line("BATTLE", line);
        }
        self.clear_roll();
        self.note_script_outcome("tick_failed", outcome)?;
        Ok(true)
    }

    /// Publishes `draw` as the one draw waiting for a phone, with the hand's next stamp.
    fn publish_draw(&self, draw: &PendingDraw) -> u64 {
        let mut hand = match self.resource(HAND_RESOURCE) {
            Some(Value::Object(hand)) => hand,
            _ => Map::new(),
        };
        let stamp = hand.get("stamp").and_then(Value::as_u64).unwrap_or(0) + 1;
        hand.insert("stamp".to_owned(), Value::from(stamp));
        hand.insert(
            "draw_waiting".to_owned(),
            json!({
                "id": draw.who,
                "kind": draw.kind,
                "count": draw.count,
                "sides": draw.sides,
                "stamp": stamp,
            }),
        );
        self.set_resource(HAND_RESOURCE, Value::Object(hand));
        stamp
    }

    /// Forgets the phones' rolls once the tick they were for has run.
    fn clear_roll(&self) {
        let has_fields = {
            let world = self.engine.state().world.borrow();
            world
                .get_dynamic_resource(HAND_RESOURCE)
                .and_then(Value::as_object)
                .is_some_and(|hand| {
                    hand.contains_key("rolled") || hand.contains_key("draw_waiting")
                })
        };
        if !has_fields {
            return;
        }
        let Some(Value::Object(mut hand)) = self.resource(HAND_RESOURCE) else {
            return;
        };
        hand.remove("rolled");
        hand.remove("draw_waiting");
        self.set_resource(HAND_RESOURCE, Value::Object(hand));
    }

    /// Ticks until the active combatant changes or the battle ends.
    pub(crate) fn step(&mut self) -> Result<(), BattleError> {
        self.ensure_started()?;
        let active = self.active_combatant();
        for _ in 0..MAXIMUM_TICKS_PER_STEP {
            if self.has_ended() || !self.advance()? {
                return Ok(());
            }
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
                error: self
                    .reload_errors
                    .first()
                    .map(|(_, failure)| failure.message().to_owned()),
            },
            script_error: self.script_error.clone(),
        }
    }

    /// The rules' answer to host question `name` (`rules.query`).
    pub(crate) fn query(&self, name: &str, args: &Value) -> Result<Value, BattleError> {
        self.engine
            .query(name, args)
            .map_err(|message| BattleError::Script { message })
    }

    /// Adds a combatant to the live battle (`rules.add_combatant`).
    pub(crate) fn add_combatant(&self, entry: &Value, side: &str) -> Result<Value, BattleError> {
        self.engine
            .add_combatant(entry, side)
            .map_err(|message| BattleError::Script { message })
    }

    /// Removes a combatant from the live battle (`rules.remove_combatant`).
    pub(crate) fn remove_combatant(&self, id: &str) -> Result<Value, BattleError> {
        self.engine
            .remove_combatant(id)
            .map_err(|message| BattleError::Script { message })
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

    pub(crate) fn sync_hero_states(
        &mut self,
        states: &[HeroBattleState],
    ) -> Result<usize, BattleError> {
        self.ensure_started()?;
        let mut world = self.engine.state().world.borrow_mut();
        apply_hero_states_to_world(&mut world, states)
            .map_err(|message| BattleError::Script { message })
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
        self.engine
            .state()
            .world
            .borrow()
            .get_dynamic_resource(STATE_RESOURCE)
            .and_then(|state| state.get("phase"))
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

/// Whether a phone plays any hero (`battle.hand.controlled`).
fn plays_a_hero(hand: Option<&Value>) -> bool {
    hand.and_then(|hand| hand.get("controlled"))
        .and_then(Value::as_object)
        .is_some_and(|controlled| {
            controlled
                .values()
                .any(|played| played.as_bool() == Some(true))
        })
}

/// Whether a draw waits for a phone that has not rolled it.
fn draw_waits(hand: Option<&Value>) -> bool {
    let Some(hand) = hand else {
        return false;
    };
    let Some(who) = hand
        .get("draw_waiting")
        .and_then(|draw| draw.get("id"))
        .and_then(Value::as_str)
    else {
        return false;
    };
    hand.get("rolled")
        .and_then(|rolled| rolled.get(who))
        .is_none_or(Value::is_null)
}
