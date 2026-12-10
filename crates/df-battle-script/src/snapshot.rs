//! What the page draws: the battle's state read from the ECS world, plus the reload status
//! (`planning/battle-lua.md`, "The snapshot"). Component and resource values are the JSON the Lua
//! scripts wrote; their fields are the contract's, owned by the rules and gameplay scripts.
use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use countersplat_ecs::{Value, World};

use crate::grid::{BattleGrid, GridSquare};

/// The ECS component that marks an entity as a combatant.
const COMBATANT_COMPONENT: &str = "Combatant";
/// The ECS resources the snapshot carries.
pub(crate) const TURN_RESOURCE: &str = "battle.turn";
pub(crate) const STATE_RESOURCE: &str = "battle.state";
pub(crate) const FEED_RESOURCE: &str = "battle.feed";
pub(crate) const CONFIG_RESOURCE: &str = "battle.config";
pub(crate) const PARTY_RESOURCE: &str = "battle.party";

/// One point-in-time view of the battle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BattleSnapshot {
    pub grid: GridSnapshot,
    /// Every entity with a `Combatant` component, in spawn order.
    pub combatants: Vec<CombatantSnapshot>,
    /// The `battle.turn` resource, absent before the rules set it.
    pub turn: Option<Value>,
    /// The `battle.state` resource, absent before the rules set it.
    pub state: Option<Value>,
    /// The kept `battle.feed` events, oldest first.
    pub feed: Vec<FeedEvent>,
    pub reload: ReloadStatus,
    /// The last error a script raised while starting or advancing the battle; cleared by the next
    /// call that succeeds.
    pub script_error: Option<String>,
}

/// The grid's size and its squares that are not open, as `[col, row]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridSnapshot {
    pub cols: u16,
    pub rows: u16,
    pub blocked: Vec<GridSquare>,
}

impl GridSnapshot {
    pub(crate) fn of(grid: &dyn BattleGrid) -> Self {
        let (cols, rows) = grid.size();
        let blocked = (0..rows)
            .flat_map(|row| (0..cols).map(move |col| (col, row)))
            .filter(|&(col, row)| !grid.open(col, row))
            .collect();
        Self {
            cols,
            rows,
            blocked,
        }
    }
}

/// One combatant: its entity id (valid until the next reset) and every component it has.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CombatantSnapshot {
    pub entity: String,
    pub components: BTreeMap<String, Value>,
}

/// One `host.event` call. `seq` counts from 1 after each reset, so a reader can tell new events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeedEvent {
    pub seq: u64,
    pub name: String,
    pub payload: Value,
}

/// Live reload so far: files reloaded and the newest error still standing, with file and line.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ReloadStatus {
    pub count: u64,
    pub error: Option<String>,
}

pub(crate) fn combatants(world: &World) -> Vec<CombatantSnapshot> {
    let entities = world.entities();
    let mut snapshots = Vec::with_capacity(entities.len());
    for entity in entities {
        if world.get_dynamic(entity, COMBATANT_COMPONENT).is_none() {
            continue;
        }
        let components = world
            .dynamic_component_names(entity)
            .into_iter()
            .filter_map(|name| {
                world
                    .get_dynamic(entity, &name)
                    .cloned()
                    .map(|value| (name, value))
            })
            .collect();
        snapshots.push(CombatantSnapshot {
            entity: entity.to_string(),
            components,
        });
    }
    snapshots
}

/// The runtime's bounded feed; `battle.feed` mirrors it for scripts that read the feed.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub(crate) struct Feed {
    events: VecDeque<FeedEvent>,
    last_seq: u64,
}

impl Feed {
    pub(crate) fn push(&mut self, name: String, payload: Value, limit: usize) {
        self.last_seq += 1;
        self.events.push_back(FeedEvent {
            seq: self.last_seq,
            name,
            payload,
        });
        while self.events.len() > limit {
            self.events.pop_front();
        }
    }

    /// The event pushed last.
    pub(crate) fn newest(&self) -> Option<&FeedEvent> {
        self.events.back()
    }

    pub(crate) fn len(&self) -> usize {
        self.events.len()
    }

    pub(crate) fn events(&self) -> Vec<FeedEvent> {
        self.events.iter().cloned().collect()
    }

    pub(crate) fn as_resource(&self) -> Value {
        serde_json::json!(self.events)
    }
}
