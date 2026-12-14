//! The page's [`BattleView`] from a battle runtime snapshot (`df_battle_script::BattleSnapshot`):
//! the combatants from their ECS components (`Combatant`, `Position`, `Health`, `Conditions`,
//! `DeathSaves`), the turn and state resources, the newest feed events as text, and the reload and
//! script errors. Field names are the contract's (planning/battle-lua.md, "State in the ECS").
use std::collections::BTreeMap;

use serde_json::Value;

use df_battle_script::{BattleGrid, BattleSnapshot, CombatantSnapshot, Cover, FeedEvent};
use df_battlefield::figures::height_m;
use df_battlefield::weapons::build_loadout_from_ids;
use df_battlefield::wire::{
    BattleView, CombatantView, CombatantVisual, CoverView, CreatureSize, DataFailureView, FeedLine,
    GridView, InspectView, ReloadView, SceneView, ShotView, Side, WeaponLoadout,
};

use crate::feed::{
    ATTACK_EVENT, CAST_ENDS, HIDDEN_EVENTS, actor_of, actor_str, area_of, cue_of, describe,
    path_of, shots_of, target_of, target_str,
};
use crate::floor::FloorGrid;
use crate::limits::{EYE_SHARE, FEED_LINES};

/// The condition key the host lists on a combatant the rules publish as Bloodied
/// (`Derived.bloodied`, `rules/init.lua` `publish`).
const BLOODIED: &str = "bloodied";

/// What the view adds to a snapshot: where it is, how it is paced and how it looks.
pub struct ViewContext<'a> {
    pub level: &'a str,
    pub grid: GridView,
    /// The level's floor. Not read: the rules give every line of fire its cover. Kept until
    /// `routes.rs` stops passing it.
    pub floor: Option<&'a FloorGrid>,
    pub paused: bool,
    pub tick_ms: u32,
    pub scene: Option<SceneView>,
    /// Scene manifests that could not be read, as `scene file: why`.
    pub scene_problems: Vec<String>,
    /// The data files that failed to load and still stand.
    pub data_failures: Vec<DataFailureView>,
}

/// The view of `snapshot`.
pub fn battle_view(snapshot: &BattleSnapshot, context: ViewContext<'_>) -> BattleView {
    let mut unreadable = context.scene_problems;
    let mut combatants = Vec::with_capacity(snapshot.combatants.len());
    for combatant in &snapshot.combatants {
        match combatant_view(combatant) {
            Ok(view) => combatants.push(view),
            Err(missing) => unreadable.push(format!("{}: {missing}", combatant.entity)),
        }
    }
    number_shared_names(&mut combatants);
    // A spell attack's own attack roll draws its line; the cast draws only the targets no roll of
    // its caster follows up before its next cast or turn. Every line has the rules' cover (an
    // event recorded before the rules gave one counts as clear).
    let shots = |name: &str, payload: &Value, later: &[&FeedEvent]| -> Vec<ShotView> {
        let raw_shots = shots_of(name, payload);
        if raw_shots.is_empty() {
            return Vec::new();
        }
        let rolled: Vec<&str> = if name == ATTACK_EVENT {
            Vec::new()
        } else {
            let actor = actor_str(payload);
            later
                .iter()
                .take_while(|event| !CAST_ENDS.contains(&event.name.as_str()))
                .filter(|event| event.name == ATTACK_EVENT && actor_str(&event.payload) == actor)
                .filter_map(|event| target_str(&event.payload))
                .collect()
        };
        raw_shots
            .into_iter()
            .filter(|shot| name == ATTACK_EVENT || !rolled.contains(&shot.target.as_str()))
            .map(|shot| ShotView {
                target: shot.target,
                cover: shot.cover.unwrap_or(CoverView::None),
                hit: shot.hit,
                critical: shot.critical,
            })
            .collect()
    };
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
    // A single area cast can resolve more saves, injuries and reactions
    // than the reading window holds. Keep the start of the cut turn so
    // the TV receives the cast and its motion even on the next turn.
    // The script snapshot already bounds the history.
    let cut = shown.len().saturating_sub(FEED_LINES);
    let first = shown
        .get(..=cut)
        .and_then(|prefix| prefix.iter().rposition(|event| event.name == "turn_start"))
        .unwrap_or(cut);
    let feed: Vec<FeedLine> = {
        let names: BTreeMap<&str, &str> = combatants
            .iter()
            .map(|combatant| (combatant.id.as_str(), combatant.name.as_str()))
            .collect();
        let name_of = |id: &str| {
            names
                .get(id)
                .map_or_else(|| id.to_owned(), |name| (*name).to_owned())
        };
        let mut motions = crate::motions::cues_by_line(&snapshot.feed);
        shown[first..]
            .iter()
            .enumerate()
            .map(|(index, event)| FeedLine {
                seq: event.seq,
                kind: event.name.clone(),
                text: describe(&event.name, &event.payload, &name_of),
                actor: actor_of(&event.payload),
                target: target_of(&event.payload),
                path: path_of(&event.payload),
                shots: shots(&event.name, &event.payload, &shown[first + index + 1..]),
                area: area_of(&event.payload),
                cue: cue_of(&event.name, &event.payload, &shown[first + index + 1..]),
                motions: motions.remove(&event.seq).unwrap_or_default(),
            })
            .collect()
    };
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
        feed,
        reload: ReloadView {
            count: snapshot.reload.count,
            error: snapshot.reload.error.clone(),
        },
        script_error: snapshot.script_error.clone(),
        unreadable,
        paused: context.paused,
        tick_ms: context.tick_ms,
        scene: context.scene,
        data_failures: context.data_failures,
        // The arena's music director fills it in (`Arena::music`).
        music: None,
        // The arena fills in the opening and the hero waiting for its phone (`crate::intro`).
        opening: None,
        turn_order: crate::intro::turn_order(snapshot),
        waiting_on: None,
        // The arena throws the rolls' dice (`Arena::dice_rolls`).
        dice_rolls: Vec::new(),
        // The arena fills in the DM's line while it plays (`Arena::narration`).
        narration: None,
        gauntlet: None,
        visibility: None,
    }
}

/// Applies server-authoritative League-of-Legends-style party line-of-sight & fog of war to `view`:
/// computes the party's combined 3D visibility grid from living friendly heroes, updates `explored`
/// persistently, and removes any unseen enemies from `combatants`, `initiative`, `turn_order`,
/// `active`, and unseen-only feed lines so hidden foes never cross the wire.
pub fn apply_party_visibility(floor: &FloorGrid, explored: &mut Vec<u8>, view: &mut BattleView) {
    use std::collections::BTreeSet;

    use crate::sight::{DEFAULT_VISION_SQUARES, SightObserver};

    if view.phase == "ended" {
        view.visibility = None;
        return;
    }

    let living_heroes: Vec<SightObserver> = view
        .combatants
        .iter()
        .filter(|c| c.side == Side::Heroes && c.hit_points > 0)
        .map(|c| SightObserver {
            col: c.col,
            row: c.row,
            eye_m: height_m(c.size) * EYE_SHARE,
            radius_squares: DEFAULT_VISION_SQUARES,
        })
        .collect();
    let observers = if living_heroes.is_empty() {
        let downed_heroes: Vec<SightObserver> = view
            .combatants
            .iter()
            .filter(|c| c.side == Side::Heroes)
            .map(|c| SightObserver {
                col: c.col,
                row: c.row,
                eye_m: 0.45,
                radius_squares: 2,
            })
            .collect();
        if downed_heroes.is_empty() {
            view.visibility = None;
            return;
        }
        downed_heroes
    } else {
        living_heroes
    };

    let vis = floor.party_visibility(&observers, explored);
    let mut visible_ids: BTreeSet<String> = BTreeSet::new();
    for c in &view.combatants {
        let seen = match c.side {
            Side::Heroes => true,
            Side::Enemies => floor.combatant_visible_to_party(
                &observers,
                c.col,
                c.row,
                c.size.squares(),
                height_m(c.size) * EYE_SHARE,
            ),
        };
        if seen {
            visible_ids.insert(c.id.clone());
        }
    }

    view.combatants.retain(|c| visible_ids.contains(&c.id));
    view.initiative.retain(|id| visible_ids.contains(id));
    view.turn_order
        .retain(|slot| visible_ids.contains(&slot.id));
    if let Some(active) = &view.active
        && !visible_ids.contains(active)
    {
        view.active = None;
    }
    view.feed.retain(|line| {
        let actor_ok = line
            .actor
            .as_deref()
            .is_none_or(|id| visible_ids.contains(id));
        let target_visible = line
            .target
            .as_deref()
            .is_some_and(|id| visible_ids.contains(id));
        actor_ok || target_visible
    });
    // A figure the party cannot see has no motion to show.
    for line in &mut view.feed {
        line.motions.retain(|cue| visible_ids.contains(&cue.actor));
    }
    view.visibility = Some(vis);
}

/// Superseded by [`inspected`] (`Arena::inspect`, the rules' answer); `routes.rs` still calls it.
///
/// Square (`col`, `row`) of `snapshot`'s battle on `floor`, seen from its active combatant: the
/// terrain cover a Medium creature there has from it, eye to eye, and the grid distance from its
/// space as the rules count it in `rules/grid.lua`: 5 ft a square, diagonals included, or the
/// floor height difference from its corner square rounded to the nearest 5 ft when that is more.
pub fn inspect_view(
    snapshot: &BattleSnapshot,
    floor: &FloorGrid,
    col: u16,
    row: u16,
) -> InspectView {
    let active = snapshot
        .turn
        .as_ref()
        .and_then(|turn| turn.get("active"))
        .and_then(Value::as_str);
    let from = snapshot
        .combatants
        .iter()
        .filter_map(|combatant| combatant_view(combatant).ok())
        .find(|combatant| Some(combatant.id.as_str()) == active);
    let open = floor.is_open(col, row);
    let seen = from.as_ref().map(|from| {
        let width = from.size.squares();
        let gap = |start: u16, at: u16| {
            let end = start.saturating_add(width.saturating_sub(1));
            start.saturating_sub(at).max(at.saturating_sub(end))
        };
        let flat_ft = u32::from(gap(from.col, col).max(gap(from.row, row))) * 5;
        let vertical_ft = floor
            .floor_height(from.col, from.row)
            .zip(floor.floor_height(col, row))
            .map_or(0, |(start, end)| {
                // Feet in a metre, as `rules/grid.lua` counts them; a floor difference is a few
                // metres.
                ((start - end).abs() / 0.3048 / 5.0).round() as u32 * 5
            });
        let distance_ft = flat_ft.max(vertical_ft);
        let cover = open.then(|| {
            let eye = |size: CreatureSize| height_m(size) * EYE_SHARE;
            cover_view(floor.cover3d(
                (from.col, from.row),
                eye(from.size),
                (col, row),
                eye(CreatureSize::Medium),
            ))
        });
        (from.id.clone(), cover, distance_ft)
    });
    InspectView {
        col,
        row,
        height_m: floor.floor_height(col, row),
        open,
        from: seen.as_ref().map(|(id, _, _)| id.clone()),
        cover: seen.as_ref().and_then(|(_, cover, _)| *cover),
        distance_ft: seen.map(|(_, _, distance_ft)| distance_ft),
    }
}

/// Square (`col`, `row`) on `floor` as the rules answer `rules.query("inspect")` (`answer`:
/// the active combatant it is seen from, the grid distance from its space and the cover a Medium
/// creature standing there has from it), with the square's floor height and whether it is open.
pub fn inspected(answer: &Value, floor: &FloorGrid, col: u16, row: u16) -> InspectView {
    InspectView {
        col,
        row,
        height_m: floor.floor_height(col, row),
        open: floor.is_open(col, row),
        from: answer
            .get("from")
            .and_then(Value::as_str)
            .map(str::to_owned),
        cover: answer
            .get("cover")
            .and_then(Value::as_str)
            .and_then(CoverView::from_key),
        distance_ft: answer
            .get("distance_ft")
            .and_then(Value::as_u64)
            .and_then(|feet| u32::try_from(feet).ok()),
    }
}

/// The wire's name of `cover`.
pub fn cover_view(cover: Cover) -> CoverView {
    match cover {
        Cover::None => CoverView::None,
        Cover::Half => CoverView::Half,
        Cover::ThreeQuarters => CoverView::ThreeQuarters,
        Cover::Total => CoverView::Total,
    }
}

/// A combatant from its components, or the component or field it lacks.
pub(crate) fn combatant_view(combatant: &CombatantSnapshot) -> Result<CombatantView, String> {
    let component = |name: &str| {
        combatant
            .components
            .get(name)
            .ok_or_else(|| format!("no {name}"))
    };
    let info = component("Combatant")?;
    let position = component("Position")?;
    let health = component("Health")?;
    fn str_field<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
        value
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("no {key}"))
    }
    let text = |value: &Value, key: &str| str_field(value, key).map(str::to_owned);
    let number = |value: &Value, key: &str| {
        value
            .get(key)
            .and_then(|field| field.as_i64().or_else(|| field.as_f64().map(|n| n as i64)))
            .ok_or_else(|| format!("no {key}"))
    };
    let square = |key: &str| {
        number(position, key).and_then(|n| u16::try_from(n).map_err(|_| format!("bad {key}")))
    };
    let side_key = str_field(info, "side")?;
    let side = Side::from_key(side_key).ok_or_else(|| format!("unknown side {side_key}"))?;
    let size_key = str_field(info, "size")?;
    let size =
        CreatureSize::from_key(size_key).ok_or_else(|| format!("unknown size {size_key}"))?;
    let mut conditions: Vec<String> = combatant
        .components
        .get("Conditions")
        .and_then(Value::as_object)
        .map(|conditions| conditions.keys().cloned().collect())
        .unwrap_or_default();
    let hit_points = number(health, "hp")?;
    let maximum = number(health, "max")?;
    // The rules decide Bloodied and publish it; the page only draws what is listed.
    if derived(combatant, "bloodied").and_then(Value::as_bool) == Some(true) {
        conditions.push(BLOODIED.to_owned());
    }
    conditions.sort();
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
    let visual = loadout_from_stats(combatant).map(|loadout| CombatantVisual {
        loadout: Some(loadout),
        ..CombatantVisual::default()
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
        maximum,
        temporary: number(health, "temp").unwrap_or(0),
        conditions,
        death_saves,
        visual,
    })
}

/// Extracts a closed SRD 5.2.1 [`WeaponLoadout`] from a combatant's Lua `Stats` component
/// (`attacks[*].weapon`, `shield`, `focus`), returning `None` for unarmed/natural-weapon creatures.
fn loadout_from_stats(combatant: &CombatantSnapshot) -> Option<WeaponLoadout> {
    loadout_of(combatant.components.get("Stats")?)
}

/// [`loadout_from_stats`] of a `Stats` component alone.
pub(crate) fn loadout_of(stats: &Value) -> Option<WeaponLoadout> {
    let attack_ids: Vec<&str> = stats
        .get("attacks")
        .and_then(Value::as_array)
        .map(|attacks| {
            attacks
                .iter()
                .filter_map(|attack| {
                    attack.get("weapon").and_then(Value::as_str).or_else(|| {
                        if attack.get("natural").and_then(Value::as_bool) == Some(true) {
                            None
                        } else {
                            attack.get("id").and_then(Value::as_str)
                        }
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let has_shield = stats.get("shield").and_then(Value::as_bool) == Some(true);
    let has_focus = stats.get("focus").and_then(Value::as_bool) == Some(true);
    let focus_id = has_focus.then(|| {
        if matches!(
            stats.get("class").and_then(Value::as_str),
            Some("cleric" | "paladin")
        ) {
            "holy_symbol_amulet"
        } else {
            "arcane_focus_wand"
        }
    });
    build_loadout_from_ids(&attack_ids, has_shield, focus_id)
}

/// Field `key` of what the rules publish of `combatant` (its `Derived` component: `ac`,
/// `bloodied`).
pub(crate) fn derived<'a>(combatant: &'a CombatantSnapshot, key: &str) -> Option<&'a Value> {
    combatant.components.get("Derived")?.get(key)
}

/// Numbers names that several combatants share (`Goblin 1`, `Goblin 2`) in snapshot order.
pub(crate) fn number_shared_names(combatants: &mut [CombatantView]) {
    let mut totals: BTreeMap<&str, usize> = BTreeMap::new();
    for combatant in combatants.iter() {
        *totals.entry(combatant.name.as_str()).or_default() += 1;
    }
    let mut seen: BTreeMap<String, usize> = totals
        .into_iter()
        .filter(|(_, total)| *total > 1)
        .map(|(name, _)| (name.to_owned(), 0))
        .collect();
    if seen.is_empty() {
        return;
    }
    for combatant in combatants.iter_mut() {
        if let Some(count) = seen.get_mut(&combatant.name) {
            *count += 1;
            combatant.name = format!("{} {count}", combatant.name);
        }
    }
}
