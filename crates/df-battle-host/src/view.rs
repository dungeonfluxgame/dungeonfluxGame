//! The page's [`BattleView`] from a battle runtime snapshot (`df_battle_script::BattleSnapshot`):
//! the combatants from their ECS components (`Combatant`, `Position`, `Health`, `Conditions`,
//! `DeathSaves`), the turn and state resources, the newest feed events as text, and the reload and
//! script errors. Field names are the contract's (planning/battle-lua.md, "State in the ECS").
use std::collections::BTreeMap;

use df_battle_script::{BattleSnapshot, CombatantSnapshot};
use df_battlefield::wire::{
    BattleView, CombatantView, CreatureSize, FeedLine, GridView, ReloadView, SceneView, Side,
};
use serde_json::Value;

use crate::feed::{HIDDEN_EVENTS, actor_of, describe, path_of, target_of};
use crate::limits::FEED_LINES;

/// What the view adds to a snapshot: where it is, how it is paced and how it looks.
pub struct ViewContext<'a> {
    pub level: &'a str,
    pub grid: GridView,
    pub paused: bool,
    pub tick_ms: u32,
    pub scene: Option<SceneView>,
    /// Scene manifests that could not be read, as `scene file: why`.
    pub scene_problems: Vec<String>,
}

/// The view of `snapshot`.
pub fn battle_view(snapshot: &BattleSnapshot, context: ViewContext<'_>) -> BattleView {
    let mut unreadable = context.scene_problems;
    let mut combatants = Vec::new();
    for combatant in &snapshot.combatants {
        match combatant_view(combatant) {
            Ok(view) => combatants.push(view),
            Err(missing) => unreadable.push(format!("{}: {missing}", combatant.entity)),
        }
    }
    number_shared_names(&mut combatants);
    let names: BTreeMap<String, String> = combatants
        .iter()
        .map(|combatant| (combatant.id.clone(), combatant.name.clone()))
        .collect();
    let name_of = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.to_owned());
    let turn = snapshot.turn.as_ref();
    let state = snapshot.state.as_ref();
    let text = |value: Option<&Value>, key: &str| {
        value
            .and_then(|value| value.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let shown: Vec<_> = snapshot
        .feed
        .iter()
        .filter(|event| !HIDDEN_EVENTS.contains(&event.name.as_str()))
        .collect();
    let first = shown.len().saturating_sub(FEED_LINES);
    BattleView {
        level: context.level.to_owned(),
        grid: context.grid,
        round: turn
            .and_then(|turn| turn.get("round"))
            .and_then(Value::as_u64)
            .and_then(|round| u32::try_from(round).ok())
            .unwrap_or(0),
        active: text(turn, "active"),
        initiative: turn
            .and_then(|turn| turn.get("order"))
            .and_then(Value::as_array)
            .map(|order| {
                order
                    .iter()
                    .filter_map(|id| id.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        combatants,
        phase: text(state, "phase").unwrap_or_else(|| "starting".to_owned()),
        winner: text(state, "winner"),
        reason: text(state, "reason"),
        feed: shown[first..]
            .iter()
            .map(|event| FeedLine {
                seq: event.seq,
                kind: event.name.clone(),
                text: describe(&event.name, &event.payload, &name_of),
                actor: actor_of(&event.payload),
                target: target_of(&event.payload),
                path: path_of(&event.payload),
            })
            .collect(),
        reload: ReloadView {
            count: snapshot.reload.count,
            error: snapshot.reload.error.clone(),
        },
        script_error: snapshot.script_error.clone(),
        unreadable,
        paused: context.paused,
        tick_ms: context.tick_ms,
        scene: context.scene,
    }
}

/// A combatant from its components, or the component or field it lacks.
fn combatant_view(combatant: &CombatantSnapshot) -> Result<CombatantView, String> {
    let component = |name: &str| {
        combatant
            .components
            .get(name)
            .ok_or_else(|| format!("no {name}"))
    };
    let info = component("Combatant")?;
    let position = component("Position")?;
    let health = component("Health")?;
    let text = |value: &Value, key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| format!("no {key}"))
    };
    let number = |value: &Value, key: &str| {
        value
            .get(key)
            .and_then(|field| field.as_i64().or_else(|| field.as_f64().map(|n| n as i64)))
            .ok_or_else(|| format!("no {key}"))
    };
    let square = |key: &str| {
        number(position, key).and_then(|n| u16::try_from(n).map_err(|_| format!("bad {key}")))
    };
    let side_key = text(info, "side")?;
    let side = Side::from_key(&side_key).ok_or_else(|| format!("unknown side {side_key}"))?;
    let size_key = text(info, "size")?;
    let size =
        CreatureSize::from_key(&size_key).ok_or_else(|| format!("unknown size {size_key}"))?;
    let mut conditions: Vec<String> = combatant
        .components
        .get("Conditions")
        .and_then(Value::as_object)
        .map(|conditions| conditions.keys().cloned().collect())
        .unwrap_or_default();
    conditions.sort();
    let hit_points = number(health, "hp")?;
    let dying = hit_points <= 0 && !conditions.iter().any(|condition| condition == "dead");
    let death_saves = combatant
        .components
        .get("DeathSaves")
        .filter(|saves| dying && saves.get("stable").and_then(Value::as_bool) != Some(true))
        .map(|saves| {
            let count = |key: &str| {
                saves
                    .get(key)
                    .and_then(Value::as_u64)
                    .and_then(|n| u8::try_from(n).ok())
                    .unwrap_or(0)
            };
            (count("successes"), count("failures"))
        });
    Ok(CombatantView {
        id: text(info, "id")?,
        name: text(info, "name")?,
        side,
        kind: text(info, "kind")?,
        size,
        col: square("col")?,
        row: square("row")?,
        hit_points,
        maximum: number(health, "max")?,
        temporary: number(health, "temp").unwrap_or(0),
        conditions,
        death_saves,
    })
}

/// Numbers names that several combatants share (`Goblin 1`, `Goblin 2`) in snapshot order.
fn number_shared_names(combatants: &mut [CombatantView]) {
    let mut totals: BTreeMap<String, usize> = BTreeMap::new();
    for combatant in combatants.iter() {
        *totals.entry(combatant.name.clone()).or_default() += 1;
    }
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for combatant in combatants.iter_mut() {
        if totals[&combatant.name] > 1 {
            let count = seen.entry(combatant.name.clone()).or_default();
            *count += 1;
            combatant.name = format!("{} {count}", combatant.name);
        }
    }
}
