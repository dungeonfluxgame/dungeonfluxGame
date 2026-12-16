//! Seeded dice rolling, phone-held draws, and bounded answered draw history for the `host` API.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, atomic::AtomicBool},
};

use mlua::{Lua, Table};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::limits::{MAXIMUM_DICE_PER_ROLL, MAXIMUM_DIE_SIDES};

use super::{
    HAND_RESOURCE, HostState, MAX_ANSWERED_DRAWS, MAX_IDENTIFIER_BYTES, charge_host_budget,
    logging::{UnheldLogBudget, record_line},
};

/// A tick run while a phone plays a hero: its log lines wait for its end, and the first draw a
/// phone must roll stops it, to be undone and played again once the phone has rolled.
#[derive(Debug, Default)]
pub(crate) struct HeldTick {
    pub(crate) lines: Vec<String>,
    pub(crate) pending: Option<PendingDraw>,
}

/// A draw for a phone-played hero that has not rolled yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingDraw {
    /// The hero's combatant id.
    pub(crate) who: String,
    /// The draw's kind as the rules name it (`attack`, `damage`, `save`).
    pub(crate) kind: String,
    pub(crate) count: u32,
    pub(crate) sides: u32,
}

/// Dice the player rolls themselves; the dev runtime answers each at once from the seeded dice.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub(crate) struct Draws {
    pub(super) answered: BTreeMap<String, Vec<u32>>,
    #[serde(default)]
    pub(super) order: VecDeque<String>,
    pub(super) last_id: u64,
}

impl Draws {
    /// Stores an answered draw and evicts the oldest entries beyond [`MAX_ANSWERED_DRAWS`].
    fn record(&mut self, id: String, faces: Vec<u32>) {
        if !self.answered.contains_key(&id) {
            self.order.push_back(id.clone());
        }
        self.answered.insert(id, faces);
        while self.answered.len() > MAX_ANSWERED_DRAWS {
            if let Some(oldest) = self.order.pop_front() {
                self.answered.remove(&oldest);
            } else if let Some(first_key) = self.answered.keys().next().cloned() {
                self.answered.remove(&first_key);
            } else {
                break;
            }
        }
    }

    /// Validates checkpoint draw bounds and rebuilds the FIFO eviction order deterministically.
    pub(crate) fn validated_for_restore(&self) -> Result<Self, String> {
        if self.answered.len() > MAX_ANSWERED_DRAWS {
            return Err(format!(
                "the checkpoint exceeds the maximum answered draw count ({MAX_ANSWERED_DRAWS})"
            ));
        }
        if self.order.len() > MAX_ANSWERED_DRAWS {
            return Err(format!(
                "the checkpoint exceeds the maximum answered draw order length \
                 ({MAX_ANSWERED_DRAWS})"
            ));
        }
        let max_faces = usize::try_from(MAXIMUM_DICE_PER_ROLL).unwrap_or(1_000);
        for (id, faces) in &self.answered {
            if id.len() > MAX_IDENTIFIER_BYTES {
                return Err(format!(
                    "checkpoint draw id exceeds maximum length ({MAX_IDENTIFIER_BYTES} bytes)"
                ));
            }
            if faces.len() > max_faces {
                return Err(format!(
                    "checkpoint draw '{id}' exceeds maximum dice count ({max_faces})"
                ));
            }
        }
        let mut seen = BTreeSet::new();
        let mut order = VecDeque::with_capacity(self.answered.len());
        for id in &self.order {
            if self.answered.contains_key(id) && seen.insert(id.clone()) {
                order.push_back(id.clone());
            }
        }
        for id in self.answered.keys() {
            if seen.insert(id.clone()) {
                order.push_back(id.clone());
            }
        }
        Ok(Self {
            answered: self.answered.clone(),
            order,
            last_id: self.last_id,
        })
    }
}

pub(super) fn roll(state: &HostState, count: i64, sides: i64) -> mlua::Result<Vec<u32>> {
    let (count, sides) = dice_spec(count, sides)?;
    let mut dice = state.dice.borrow_mut();
    // The seed is always drawn, so the stream stays in step when recorded faces are given out.
    let seeded: Vec<u32> = (0..count).map(|_| dice.face(sides)).collect();
    let mut tape = state.tape.borrow_mut();
    let faces = tape.recorded_faces(count, sides).unwrap_or(seeded);
    tape.note_roll(count, sides, &faces);
    Ok(faces)
}

/// A roll's dice count and sides, checked.
fn dice_spec(count: i64, sides: i64) -> mlua::Result<(u32, u32)> {
    if !(1..=MAXIMUM_DICE_PER_ROLL).contains(&count) {
        return Err(mlua::Error::runtime(format!(
            "dice count must be 1 to {MAXIMUM_DICE_PER_ROLL}, got {count}"
        )));
    }
    let Ok(sides) = u32::try_from(sides) else {
        return Err(mlua::Error::runtime(format!(
            "die sides must be 1 to {MAXIMUM_DIE_SIDES}"
        )));
    };
    if !(1..=MAXIMUM_DIE_SIDES).contains(&i64::from(sides)) {
        return Err(mlua::Error::runtime(format!(
            "die sides must be 1 to {MAXIMUM_DIE_SIDES}, got {sides}"
        )));
    }
    let count = u32::try_from(count).map_err(|_| {
        mlua::Error::runtime(format!("dice count must be 1 to {MAXIMUM_DICE_PER_ROLL}"))
    })?;
    Ok((count, sides))
}

/// A hero's dice. In a held tick, a phone-played hero that has not rolled stops the tick here:
/// the draw is kept for the phone and the tick is undone (`crate::battle`).
pub(super) fn request_draw(
    lua: &Lua,
    state: &HostState,
    unheld_budget: &UnheldLogBudget,
    budget_exhausted: &Option<Arc<AtomicBool>>,
    kind: &str,
    who: &str,
    spec: &Table,
) -> mlua::Result<String> {
    if kind.is_empty() || kind.len() > MAX_IDENTIFIER_BYTES {
        return Err(mlua::Error::runtime(format!(
            "draw kind must be 1 to {MAX_IDENTIFIER_BYTES} bytes"
        )));
    }
    if who.is_empty() || who.len() > MAX_IDENTIFIER_BYTES {
        return Err(mlua::Error::runtime(format!(
            "draw combatant id must be 1 to {MAX_IDENTIFIER_BYTES} bytes"
        )));
    }
    let count: i64 = spec.get("count")?;
    let sides: i64 = spec.get("sides")?;
    let dice_cost = count.clamp(1, MAXIMUM_DICE_PER_ROLL) as u64;
    charge_host_budget(lua, budget_exhausted, dice_cost)?;
    if phone_must_roll(state, who)? {
        let (count, sides) = dice_spec(count, sides)?;
        if let Some(held) = state.held.borrow_mut().as_mut() {
            held.pending.get_or_insert_with(|| PendingDraw {
                who: who.to_owned(),
                kind: kind.to_owned(),
                count,
                sides,
            });
        }
        return Err(mlua::Error::runtime(format!(
            "{who}'s {kind} draw waits for its phone"
        )));
    }
    let faces = roll(state, count, sides)?;
    let mut draws = state.draws.borrow_mut();
    draws.last_id += 1;
    let id = format!("draw-{}", draws.last_id);
    let fields = serde_json::json!({ "id": id, "kind": kind, "who": who, "faces": faces });
    draws.record(id.clone(), faces);
    drop(draws);
    let written = record_line(lua, state, unheld_budget, "draw", &fields)?;
    charge_host_budget(lua, budget_exhausted, (written as u64).max(1))?;
    Ok(id)
}

/// Whether `who`'s draw must wait for its phone: a tick is held, a phone plays `who`, and it has
/// not rolled for this tick.
fn phone_must_roll(state: &HostState, who: &str) -> mlua::Result<bool> {
    if state.held.borrow().is_none() {
        return Ok(false);
    }
    let world = state
        .world
        .try_borrow()
        .map_err(|_| mlua::Error::runtime("the battle world is in use"))?;
    let Some(hand) = world.get_dynamic_resource(HAND_RESOURCE) else {
        return Ok(false);
    };
    let controlled = hand
        .get("controlled")
        .and_then(|controlled| controlled.get(who))
        .and_then(JsonValue::as_bool)
        == Some(true);
    let rolled = hand
        .get("rolled")
        .and_then(|rolled| rolled.get(who))
        .is_some_and(|stamp| !stamp.is_null());
    Ok(controlled && !rolled)
}
