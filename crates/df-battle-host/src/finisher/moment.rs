//! The killing blows a finisher may follow, read from the battle feed: a `damage` event by a hero
//! that takes a foe from above 0 Hit Points to 0 (SRD 5.2.1 p. 17, "Dropping to 0 Hit Points"),
//! and how dramatic it was ([`Drama`]). Reading only: the rules decided the blow.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use df_battle_script::{BattleSnapshot, FeedEvent};
use df_battlefield::finisher::Drama;
use df_battlefield::wire::{CombatantView, CreatureSize, Side};

use crate::feed::{ATTACK_EVENT, DAMAGE_EVENT, SPELL_EVENT, actor_of, target_of};

/// The start of a turn: a move named before it belongs to another turn.
const TURN_START_EVENT: &str = "turn_start";

/// One combatant of a finisher, as the battle shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fighter {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub size: CreatureSize,
}

impl Fighter {
    pub fn of(combatant: &CombatantView) -> Self {
        Self {
            id: combatant.id.clone(),
            name: combatant.name.clone(),
            kind: combatant.kind.clone(),
            size: combatant.size,
        }
    }
}

/// A hero's killing blow on a foe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kill {
    /// The damage event; 0 for one asked for on demand.
    pub seq: u64,
    pub attacker: Fighter,
    pub target: Fighter,
    /// The weapon, attack or spell the feed names for the blow.
    pub move_name: Option<String>,
    /// The blow's first damage type that dealt damage.
    pub damage_type: Option<String>,
    pub drama: Drama,
}

/// The killing blows in `snapshot`'s feed after event `after_seq`, oldest first; `combatants` are
/// the battle's as the view shows them (their names numbered).
pub fn kills_after(
    snapshot: &BattleSnapshot,
    combatants: &[CombatantView],
    after_seq: u64,
) -> Vec<Kill> {
    let by_id: BTreeMap<&str, &CombatantView> = combatants
        .iter()
        .map(|combatant| (combatant.id.as_str(), combatant))
        .collect();
    let blow = |event: &FeedEvent| -> Option<(&CombatantView, &CombatantView)> {
        if event.name != DAMAGE_EVENT {
            return None;
        }
        let points = |key: &str| event.payload.get(key).and_then(Value::as_i64);
        if points("hp_before")? <= 0 || points("hp_after")? > 0 {
            return None;
        }
        let attacker = *by_id.get(actor_of(&event.payload)?.as_str())?;
        let target = *by_id.get(target_of(&event.payload)?.as_str())?;
        (attacker.side == Side::Heroes && target.side == Side::Enemies)
            .then_some((attacker, target))
    };
    let last_blow = snapshot
        .feed
        .iter()
        .filter(|event| blow(event).is_some())
        .map(|event| event.seq)
        .max();
    let foes_standing = combatants
        .iter()
        .any(|combatant| combatant.side == Side::Enemies && combatant.hit_points > 0);
    let boss = boss_of(snapshot, combatants);
    snapshot
        .feed
        .iter()
        .enumerate()
        .filter(|(_, event)| event.seq > after_seq)
        .filter_map(|(index, event)| {
            let (attacker, target) = blow(event)?;
            let critical = event.payload.get("critical").and_then(Value::as_bool) == Some(true);
            let drama = if !foes_standing && Some(event.seq) == last_blow {
                Drama::LastFoe
            } else if boss.as_deref() == Some(target.id.as_str()) {
                Drama::Boss
            } else if critical {
                Drama::Critical
            } else {
                Drama::KillingBlow
            };
            Some(Kill {
                seq: event.seq,
                attacker: Fighter::of(attacker),
                target: Fighter::of(target),
                move_name: move_before(&snapshot.feed[..index], &attacker.id, &target.id),
                damage_type: damage_type(&event.payload),
                drama,
            })
        })
        .collect()
}

/// The foe worth the most experience (its stat block's `xp`), when there are two foes or more
/// and it is worth more than each other one.
fn boss_of(snapshot: &BattleSnapshot, combatants: &[CombatantView]) -> Option<String> {
    let foes: BTreeSet<&str> = combatants
        .iter()
        .filter(|combatant| combatant.side == Side::Enemies)
        .map(|combatant| combatant.id.as_str())
        .collect();
    let mut worth: Vec<(u64, String)> = snapshot
        .combatants
        .iter()
        .filter_map(|combatant| {
            let id = combatant.components.get("Combatant")?.get("id")?.as_str()?;
            foes.contains(id).then_some(())?;
            let xp = combatant.components.get("Stats")?.get("xp")?.as_u64()?;
            Some((xp, id.to_owned()))
        })
        .collect();
    if worth.len() < 2 {
        return None;
    }
    worth.sort();
    let (top, id) = worth.pop()?;
    let (next, _) = worth.last()?;
    (top > *next).then_some(id)
}

/// The weapon, attack or spell `attacker` used on `target` in its turn before the blow: its
/// newest attack roll on the target, or its newest cast.
fn move_before(earlier: &[FeedEvent], attacker: &str, target: &str) -> Option<String> {
    earlier
        .iter()
        .rev()
        .take_while(|event| event.name != TURN_START_EVENT)
        .find(|event| {
            let by_attacker = actor_of(&event.payload).as_deref() == Some(attacker);
            match event.name.as_str() {
                ATTACK_EVENT => by_attacker && target_of(&event.payload).as_deref() == Some(target),
                SPELL_EVENT => by_attacker,
                _ => false,
            }
        })
        .and_then(|event| event.payload.get("name").and_then(Value::as_str))
        .map(str::to_owned)
}

/// The first damage type of `payload`'s parts that dealt damage, else its first part's.
fn damage_type(payload: &Value) -> Option<String> {
    let parts = payload.get("parts").and_then(Value::as_array)?;
    let type_of = |part: &Value| part.get("type").and_then(Value::as_str).map(str::to_owned);
    parts
        .iter()
        .find(|part| {
            part.get("taken")
                .and_then(Value::as_i64)
                .is_some_and(|taken| taken > 0)
        })
        .and_then(type_of)
        .or_else(|| parts.first().and_then(type_of))
}
