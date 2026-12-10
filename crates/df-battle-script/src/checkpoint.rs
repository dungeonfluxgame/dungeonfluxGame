//! A battle's whole state at one moment, to go back to it: every entity and its components, the
//! resources, the dice stream's place, the answered draws and the feed. The scripts keep no battle
//! state outside the world (`loader.lua`), so this is all a battle needs to go on from there.
//!
//! Entity ids name their world, and a restored world is a new one, so every string in the
//! components and resources that is one of the saved entity ids (as a value or as a key) is
//! rewritten to the restored entity's id. Living entities keep their slots, so queries list them
//! in the same order.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use countersplat_ecs::{Entity, MAX_DYNAMIC_RESOURCES, Value, World};

use crate::{
    dice::SeededDice,
    host_api::{Draws, HostState},
    limits::FEED_EVENTS,
    snapshot::Feed,
};

/// The state of a battle at one moment, serializable; restore it with
/// [`crate::BattleRuntime::restore`]. Its fields are the runtime's own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BattleCheckpoint {
    entities: Vec<SavedEntity>,
    resources: BTreeMap<String, Value>,
    dice: u64,
    draws: Draws,
    feed: Feed,
    started: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct SavedEntity {
    /// The entity's id when it was saved.
    id: String,
    slot: u32,
    parent: Option<String>,
    components: BTreeMap<String, Value>,
}

impl BattleCheckpoint {
    /// Whether the battle had started when the checkpoint was taken.
    pub(crate) fn started(&self) -> bool {
        self.started
    }
}

pub(crate) fn capture(state: &HostState, started: bool) -> BattleCheckpoint {
    let world = state.world.borrow();
    let entities = world
        .entities()
        .into_iter()
        .map(|entity| SavedEntity {
            id: entity.to_string(),
            slot: entity.index(),
            parent: world.parent(entity).map(|parent| parent.to_string()),
            components: world
                .dynamic_component_names(entity)
                .into_iter()
                .filter_map(|name| {
                    let value = world.get_dynamic(entity, &name)?.clone();
                    Some((name, value))
                })
                .collect(),
        })
        .collect();
    let resources = world
        .dynamic_resource_names()
        .into_iter()
        .filter_map(|name| {
            let value = world.get_dynamic_resource(&name)?.clone();
            Some((name, value))
        })
        .collect();
    BattleCheckpoint {
        entities,
        resources,
        dice: state.dice.borrow().position(),
        draws: state.draws.borrow().clone(),
        feed: state.feed.borrow().clone(),
        started,
    }
}

/// Replaces the world, dice, draws and feed with `checkpoint`'s. Nothing changes when the
/// checkpoint does not hold together (a slot twice, a parent that is not saved).
pub(crate) fn restore(state: &HostState, checkpoint: &BattleCheckpoint) -> Result<(), String> {
    if checkpoint.feed.len() > FEED_EVENTS {
        return Err(format!(
            "the checkpoint exceeds the maximum feed event count ({FEED_EVENTS})"
        ));
    }
    let draws = checkpoint.draws.validated_for_restore()?;
    let world = rebuild_world(checkpoint)?;
    *state.world.borrow_mut() = world;
    *state.dice.borrow_mut() = SeededDice::new(checkpoint.dice);
    *state.draws.borrow_mut() = draws;
    *state.feed.borrow_mut() = checkpoint.feed.clone();
    Ok(())
}

/// Maximum living entities allowed in a restored battle checkpoint.
pub const MAX_CHECKPOINT_ENTITIES: usize = 65_536;
/// Maximum entity slot index allowed in a restored battle checkpoint (bounds `0..=highest`).
pub const MAX_CHECKPOINT_ENTITY_SLOT: u32 = 65_535;

fn rebuild_world(checkpoint: &BattleCheckpoint) -> Result<World, String> {
    if checkpoint.entities.len() > MAX_CHECKPOINT_ENTITIES {
        return Err(format!(
            "the checkpoint exceeds the maximum entity count ({MAX_CHECKPOINT_ENTITIES})"
        ));
    }
    if checkpoint.resources.len() > MAX_DYNAMIC_RESOURCES {
        return Err(format!(
            "the checkpoint exceeds the maximum dynamic resource count ({MAX_DYNAMIC_RESOURCES})"
        ));
    }
    let mut world = World::new();
    let mut living = BTreeSet::new();
    for saved in &checkpoint.entities {
        if saved.slot > MAX_CHECKPOINT_ENTITY_SLOT {
            return Err(format!(
                "entity slot {} exceeds maximum ({MAX_CHECKPOINT_ENTITY_SLOT})",
                saved.slot
            ));
        }
        if !living.insert(saved.slot) {
            return Err("the checkpoint holds one entity slot twice".to_owned());
        }
    }
    let slots: Vec<Entity> = match living.last() {
        Some(&highest) => (0..=highest).map(|_| world.spawn()).collect(),
        None => Vec::new(),
    };
    // Free slots are given out last-freed first; freeing the highest first gives the lowest out
    // first, as a fight that lost one creature at a time from its end would.
    for (slot, entity) in slots.iter().enumerate().rev() {
        let slot = u32::try_from(slot).map_err(|_| "an entity slot is out of range")?;
        if !living.contains(&slot) {
            world.despawn(*entity);
        }
    }
    let mut ids = BTreeMap::new();
    for saved in &checkpoint.entities {
        let entity = slots
            .get(saved.slot as usize)
            .ok_or("an entity slot is out of range")?;
        ids.insert(saved.id.clone(), *entity);
    }
    let names: BTreeMap<String, String> = ids
        .iter()
        .map(|(old, entity)| (old.clone(), entity.to_string()))
        .collect();
    for saved in &checkpoint.entities {
        let entity = ids[&saved.id];
        for (name, value) in &saved.components {
            world.set_dynamic(entity, name, renamed(value, &names))?;
        }
    }
    for saved in &checkpoint.entities {
        if let Some(parent) = &saved.parent {
            let parent = ids
                .get(parent)
                .ok_or_else(|| format!("the parent {parent} of {} is not saved", saved.id))?;
            world.set_parent(ids[&saved.id], Some(*parent))?;
        }
    }
    for (name, value) in &checkpoint.resources {
        world.try_set_dynamic_resource(name, renamed(value, &names))?;
    }
    Ok(world)
}

/// `value` with every saved entity id, as a string or as an object key, replaced by its new id.
fn renamed(value: &Value, names: &BTreeMap<String, String>) -> Value {
    let rename = |text: &String| names.get(text).unwrap_or(text).clone();
    match value {
        Value::String(text) => Value::String(rename(text)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| renamed(item, names)).collect())
        }
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, item)| (rename(key), renamed(item, names)))
                .collect(),
        ),
        other => other.clone(),
    }
}
