//! What one tick did, for a replay: the dice it drew, the decisions `tactics.choose` made and the
//! events it added. A re-simulated tick is given its recorded dice instead of new ones, so a
//! replay plays the same faces even where they did not come from the seed.
use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use countersplat_ecs::Value;

use crate::snapshot::FeedEvent;

/// Maximum recorded entries retained per tick trace kind (rolls, decisions, events).
pub(crate) const MAX_TAPE_ENTRIES: usize = 8_192;

/// One `host.roll` or `host.request_draw`: how many dice of how many sides, and their faces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiceRoll {
    pub count: u32,
    pub sides: u32,
    pub faces: Vec<u32>,
}

/// One answer of `tactics.choose(id, ...)`: the combatant it chose for (the active one, or a
/// reactor answering an offer) and the action table it returned, as JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub combatant: String,
    pub action: Value,
}

/// What one `turns.tick()` did, in order within each kind.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TickTrace {
    /// False when the tick did nothing: the battle had already ended, or a draw waits for a
    /// phone (the tick was undone; see `battle.hand.draw_waiting`).
    pub ran: bool,
    pub rolls: Vec<DiceRoll>,
    pub decisions: Vec<Decision>,
    /// Every event the tick added, even ones the bounded feed has since dropped.
    pub events: Vec<FeedEvent>,
    /// The script error that stopped the tick; what it changed before stopping stays.
    pub error: Option<String>,
    /// The `battle.turn` resource after the tick.
    pub turn: Option<Value>,
    /// `battle.state.phase` after the tick.
    pub phase: Option<String>,
}

/// Collects a traced tick's rolls, decisions and events; idle between traced ticks.
#[derive(Default)]
pub(crate) struct Tape {
    active: bool,
    trace: TickTrace,
    /// The recorded rolls still to give out, oldest first. Dropped at the first roll that asks
    /// for other dice: from there the seed answers and the replay sees the difference.
    recorded: VecDeque<DiceRoll>,
}

impl Tape {
    pub(crate) fn is_active(&self) -> bool {
        self.active
    }

    /// Starts collecting; `recorded` are the dice to give out instead of the seed's.
    pub(crate) fn begin(&mut self, recorded: Vec<DiceRoll>) {
        self.active = true;
        self.trace = TickTrace::default();
        self.recorded = recorded.into();
    }

    /// Stops collecting and returns what was collected.
    pub(crate) fn finish(&mut self) -> TickTrace {
        self.active = false;
        self.recorded.clear();
        std::mem::take(&mut self.trace)
    }

    /// The recorded faces for a roll of `count` dice of `sides`, when the next recorded roll asks
    /// for exactly those dice.
    pub(crate) fn recorded_faces(&mut self, count: u32, sides: u32) -> Option<Vec<u32>> {
        let next = self.recorded.front()?;
        if next.count == count && next.sides == sides && next.faces.len() == count as usize {
            return self.recorded.pop_front().map(|roll| roll.faces);
        }
        self.recorded.clear();
        None
    }

    pub(crate) fn note_roll(&mut self, count: u32, sides: u32, faces: &[u32]) {
        if self.active && self.trace.rolls.len() < MAX_TAPE_ENTRIES {
            self.trace.rolls.push(DiceRoll {
                count,
                sides,
                faces: faces.to_vec(),
            });
        }
    }

    pub(crate) fn note_decision(&mut self, combatant: String, action: Value) {
        if self.active && self.trace.decisions.len() < MAX_TAPE_ENTRIES {
            self.trace.decisions.push(Decision { combatant, action });
        }
    }

    pub(crate) fn note_event(&mut self, event: &FeedEvent) {
        if self.active && self.trace.events.len() < MAX_TAPE_ENTRIES {
            self.trace.events.push(event.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tape_bounds_recorded_rolls_decisions_and_events() {
        let mut tape = Tape::default();
        tape.begin(Vec::new());
        let sample_event = FeedEvent {
            seq: 1,
            name: "hit".to_owned(),
            payload: Value::Null,
        };
        for i in 0..(MAX_TAPE_ENTRIES + 128) {
            tape.note_roll(1, 20, &[10]);
            tape.note_decision(format!("hero_{i}"), Value::Null);
            tape.note_event(&sample_event);
        }
        let trace = tape.finish();
        assert_eq!(trace.rolls.len(), MAX_TAPE_ENTRIES);
        assert_eq!(trace.decisions.len(), MAX_TAPE_ENTRIES);
        assert_eq!(trace.events.len(), MAX_TAPE_ENTRIES);
    }
}
