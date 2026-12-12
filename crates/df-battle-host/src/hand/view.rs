//! The [`HandView`] a phone is sent: the battle's heroes, one hero's sheet from its ECS components
//! (`Stats`, `Resources`, `Conditions`; planning/battle-lua.md "State in the ECS") and, while it
//! waits for its player, the options `battle.hand` offers it in words, with its move squares on a
//! map, or the dice it is asked to roll, and its newest roll explained (`crate::dice`). Nothing
//! here judges a rule; it only words and places what the scripts wrote.
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use serde_json::Value;

use df_battle_hand::wire::{
    DeathSaves, Economy, FeedEntry, HandOption, HandPhase, HandSide, HandView, HeroEntry,
    HeroSheet, MapFigure, MapStep, MoveMap, Offer, OfferKind, OptionGroup, OptionGroupKind,
    OptionId, OrderEntry, RollAsk, RollResult, SlotView, TurnView, UseView,
};
use df_battle_script::{BattleSnapshot, CombatantSnapshot};
use df_battlefield::dice_roll::RollView;
use df_battlefield::wire::{CombatantView, Side};

use crate::dice::explained_rolls;
use crate::feed::{HIDDEN_EVENTS, describe, title_words};
use crate::hand::options::{Placement, place};
use crate::hand::{DrawWaiting, HandState, Waiting, actor};
use crate::limits::{
    HAND_FEED_LINES, HAND_MAP_MARGIN_SQUARES, HAND_MAP_RADIUS_SQUARES, HAND_MAP_WHOLE_SQUARES,
};
use crate::view::{combatant_view, number_shared_names};

/// Conditions the sheet shows elsewhere or that are bookkeeping, not a state a player acts on.
const UNSHOWN_CONDITIONS: &[&str] = &["concentrating"];

/// Who reads the view.
pub struct HandContext<'a> {
    pub level: &'a str,
    /// The hero the phone asked about.
    pub hero: Option<&'a str>,
    /// The battle shows an earlier point of its recording.
    pub reviewing: bool,
    /// The battle holds its opening: no offer is shown until it ends.
    pub opening: bool,
}

/// A combatant's view with its raw components.
struct Fighter<'a> {
    view: CombatantView,
    raw: &'a CombatantSnapshot,
}

impl Fighter<'_> {
    fn component(&self, name: &str) -> Option<&Value> {
        self.raw.components.get(name)
    }

    fn info(&self, key: &str) -> Option<&Value> {
        self.component("Combatant").and_then(|info| info.get(key))
    }

    /// A hero a player plays: on the heroes' side, not a summoned creature or a spell's token.
    fn is_hero(&self) -> bool {
        self.view.side == Side::Heroes
            && self.info("summoner").is_none_or(Value::is_null)
            && self.info("token").and_then(Value::as_bool) != Some(true)
            && self.info("player").and_then(Value::as_bool) != Some(false)
    }

    fn summary(&self) -> String {
        let kind = title_words(&self.view.kind);
        match self.info("level").and_then(Value::as_i64) {
            Some(level) => format!("{kind} {level}"),
            None => kind,
        }
    }
}

fn fighters(snapshot: &BattleSnapshot) -> Vec<Fighter<'_>> {
    let mut views = Vec::with_capacity(snapshot.combatants.len());
    let mut raws = Vec::with_capacity(snapshot.combatants.len());
    for raw in &snapshot.combatants {
        if let Ok(view) = combatant_view(raw) {
            views.push(view);
            raws.push(raw);
        }
    }
    number_shared_names(&mut views);
    views
        .into_iter()
        .zip(raws)
        .map(|(view, raw)| Fighter { view, raw })
        .collect()
}

/// Whether `id` is a hero a phone may play in `snapshot`'s battle.
pub fn is_hero(snapshot: &BattleSnapshot, id: &str) -> bool {
    fighters(snapshot)
        .iter()
        .any(|fighter| fighter.view.id == id && fighter.is_hero())
}

fn hand_side(side: Side) -> HandSide {
    match side {
        Side::Heroes => HandSide::Heroes,
        Side::Enemies => HandSide::Enemies,
    }
}

/// The view of `snapshot` and its `battle.hand` for `context`'s phone.
pub fn hand_view(
    snapshot: &BattleSnapshot,
    hand: &HandState,
    context: &HandContext<'_>,
) -> HandView {
    let fighters = fighters(snapshot);
    let names: BTreeMap<&str, &str> = fighters
        .iter()
        .map(|fighter| (fighter.view.id.as_str(), fighter.view.name.as_str()))
        .collect();
    let name_of = |id: &str| {
        names
            .get(id)
            .map_or_else(|| id.to_owned(), |name| (*name).to_owned())
    };
    let state = snapshot.state.as_ref();
    let turn = snapshot.turn.as_ref();
    fn str_field<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a str> {
        value?.get(key)?.as_str()
    }
    let phase = match str_field(state, "phase") {
        Some("running") => HandPhase::Running,
        Some("ended") => HandPhase::Ended,
        _ => HandPhase::Starting,
    };
    let active = str_field(turn, "active");
    HandView {
        level: context.level.to_owned(),
        phase,
        winner: str_field(state, "winner").map(str::to_owned),
        round: turn
            .and_then(|turn| turn.get("round"))
            .and_then(Value::as_u64)
            .and_then(|round| u32::try_from(round).ok())
            .unwrap_or(0),
        turn: active.and_then(|active| {
            let fighter = fighters.iter().find(|fighter| fighter.view.id == active)?;
            Some(TurnView {
                id: fighter.view.id.clone(),
                name: fighter.view.name.clone(),
                side: hand_side(fighter.view.side),
            })
        }),
        heroes: fighters
            .iter()
            .filter(|fighter| fighter.is_hero())
            .map(|fighter| HeroEntry {
                id: fighter.view.id.clone(),
                name: fighter.view.name.clone(),
                summary: fighter.summary(),
                controlled: hand.controls(&fighter.view.id),
                hit_points: fighter.view.hit_points,
                maximum: fighter.view.maximum,
                visual: None,
            })
            .collect(),
        sheet: context.hero.and_then(|hero| {
            let fighter = fighters
                .iter()
                .find(|fighter| fighter.view.id == hero && fighter.is_hero())?;
            let mut sheet = sheet(snapshot, hand, fighter, &fighters, &name_of);
            if context.opening {
                sheet.offer = None;
            }
            Some(sheet)
        }),
        feed: feed(snapshot, &name_of),
        reviewing: context.reviewing,
        opening: context.opening,
        turn_order: turn_order(snapshot, &fighters),
        next_wave: None,
        visual: None,
    }
}

/// The round's turn order with names, sides and initiative totals (`crate::intro::turn_order`).
fn turn_order(snapshot: &BattleSnapshot, fighters: &[Fighter<'_>]) -> Vec<OrderEntry> {
    crate::intro::turn_order(snapshot)
        .into_iter()
        .filter_map(|slot| {
            let fighter = fighters.iter().find(|fighter| fighter.view.id == slot.id)?;
            Some(OrderEntry {
                id: slot.id,
                name: fighter.view.name.clone(),
                side: hand_side(fighter.view.side),
                initiative: slot.initiative,
                visual: None,
            })
        })
        .collect()
}

fn feed(snapshot: &BattleSnapshot, name_of: &dyn Fn(&str) -> String) -> Vec<FeedEntry> {
    let shown: Vec<_> = snapshot
        .feed
        .iter()
        .filter(|event| !HIDDEN_EVENTS.contains(&event.name.as_str()))
        .collect();
    let first = shown.len().saturating_sub(HAND_FEED_LINES);
    shown[first..]
        .iter()
        .map(|event| FeedEntry {
            seq: event.seq,
            text: describe(&event.name, &event.payload, name_of),
        })
        .collect()
}

fn count(value: Option<&Value>) -> Option<i64> {
    value.and_then(|value| value.as_i64().or_else(|| value.as_f64().map(|n| n as i64)))
}

fn small(value: Option<&Value>) -> u8 {
    count(value).map_or(0, |n| {
        u8::try_from(n.clamp(0, i64::from(u8::MAX))).unwrap_or(0)
    })
}

fn sheet(
    snapshot: &BattleSnapshot,
    hand: &HandState,
    fighter: &Fighter<'_>,
    fighters: &[Fighter<'_>],
    name_of: &dyn Fn(&str) -> String,
) -> HeroSheet {
    let stats = fighter.component("Stats");
    let resources = fighter.component("Resources");
    let conditions = fighter.component("Conditions");
    let id = fighter.view.id.as_str();
    let draw = hand.draw_waiting().filter(|draw| draw.id == id);
    // While its dice wait, the choice it made is being played: nothing else is offered.
    let waiting = hand
        .waiting()
        .filter(|waiting| waiting.id == id && draw.is_none());
    HeroSheet {
        id: id.to_owned(),
        name: fighter.view.name.clone(),
        summary: fighter.summary(),
        controlled: hand.controls(id),
        hit_points: fighter.view.hit_points,
        maximum: fighter.view.maximum,
        temporary: fighter.view.temporary,
        // The Armor Class now, with Shield and conditions, as the rules publish it.
        armor_class: count(crate::view::derived(fighter.raw, "ac")),
        speed_ft: count(stats.and_then(|stats| stats.get("speed"))),
        economy: Economy {
            action: small(resources.and_then(|res| res.get("action"))),
            bonus_action: small(resources.and_then(|res| res.get("bonus_action"))),
            reaction: small(resources.and_then(|res| res.get("reaction"))),
            movement_ft: count(resources.and_then(|res| res.get("movement_ft"))).unwrap_or(0),
        },
        conditions: fighter
            .view
            .conditions
            .iter()
            .filter(|condition| !UNSHOWN_CONDITIONS.contains(&condition.as_str()))
            .map(|condition| title_words(condition))
            .collect(),
        concentration: conditions
            .and_then(|conditions| conditions.get("concentrating"))
            .and_then(|entry| entry.get("instances"))
            .and_then(Value::as_array)
            .and_then(|instances| instances.first())
            .and_then(|instance| instance.get("spell"))
            .and_then(Value::as_str)
            .map(title_words),
        death_saves: fighter
            .view
            .death_saves
            .map(|(successes, failures)| DeathSaves {
                successes,
                failures,
            }),
        slots: slots(stats, resources),
        uses: uses(resources),
        offer: waiting
            .as_ref()
            .map(|waiting| offer(snapshot, waiting, fighter, fighters, name_of)),
        roll: draw.as_ref().map(roll_ask),
        last_roll: last_roll(snapshot, fighters, id, name_of),
        visual: None,
    }
}

/// The dice a phone is asked to roll, in words.
fn roll_ask(draw: &DrawWaiting<'_>) -> RollAsk {
    let label = match draw.kind {
        "attack" => "Attack roll".to_owned(),
        "damage" => "Damage".to_owned(),
        "save" => "Saving throw".to_owned(),
        "check" => "Ability check".to_owned(),
        "death_save" => "Death saving throw".to_owned(),
        "heal" => "Healing".to_owned(),
        other => title_words(other),
    };
    RollAsk {
        stamp: draw.stamp,
        label,
        dice: format!("{}d{}", draw.count, draw.sides),
    }
}

/// `hero`'s newest roll in the feed, explained as the table's tray explains it.
fn last_roll(
    snapshot: &BattleSnapshot,
    fighters: &[Fighter<'_>],
    hero: &str,
    name_of: &dyn Fn(&str) -> String,
) -> Option<RollResult> {
    let maxima: BTreeMap<&str, i64> = fighters
        .iter()
        .map(|fighter| (fighter.view.id.as_str(), fighter.view.maximum))
        .collect();
    let maximum_of = |id: &str| maxima.get(id).copied();
    explained_rolls(&snapshot.feed, name_of, &maximum_of)
        .iter()
        .rev()
        .find(|roll| roll.roller.as_deref() == Some(hero))
        .map(roll_result)
}

/// A roll in a few words: its dice and modifiers summed, what it needed and how it ended.
fn roll_result(roll: &RollView) -> RollResult {
    let mut sum: Vec<String> = roll
        .dice
        .iter()
        .map(|die| {
            if die.kept {
                format!("d{} {}", die.sides, die.value)
            } else {
                format!("(d{} {} set aside)", die.sides, die.value)
            }
        })
        .collect();
    sum.extend(
        roll.chips
            .iter()
            .filter(|chip| chip.amount.is_some())
            .map(|chip| chip.text.clone()),
    );
    let outcome = match (roll.outcome, &roll.health) {
        (Some(outcome), _) => Some(outcome.words().to_owned()),
        (None, Some(health)) => Some(format!(
            "{}: {} to {} of {} HP",
            health.name, health.before, health.after, health.maximum
        )),
        (None, None) => None,
    };
    RollResult {
        seq: roll.seq,
        headline: roll.headline.clone(),
        sum: format!("{} = {}", sum.join(" "), roll.total),
        need: roll
            .need
            .as_ref()
            .map(|need| format!("{} {}: {}", need.number, need.reaching, need.from)),
        outcome,
        favourable: roll.outcome.map(|outcome| outcome.favours_roller()),
    }
}

/// A move's confirm words: its cost, the feet it climbs, or the fall that ends it.
fn move_words(cost_ft: u32, climb_ft: u32, fall_ft: Option<u32>) -> String {
    match (fall_ft, climb_ft) {
        (Some(fall_ft), _) => format!("Drop here: fall {fall_ft} ft (1d6 per 10 ft, prone)"),
        (None, 0) => format!("Move here ({cost_ft} ft)"),
        (None, climb_ft) => format!("Move here ({cost_ft} ft, climb +{climb_ft})"),
    }
}

/// A list stored by the scripts as a JSON list, or as an object keyed by its 1-based place.
fn by_level(value: Option<&Value>) -> BTreeMap<u8, i64> {
    let mut levels = BTreeMap::new();
    match value {
        Some(Value::Array(list)) => {
            for (index, entry) in list.iter().enumerate() {
                if let (Ok(level), Some(n)) = (u8::try_from(index + 1), count(Some(entry))) {
                    levels.insert(level, n);
                }
            }
        }
        Some(Value::Object(map)) => {
            for (key, entry) in map {
                if let (Ok(level), Some(n)) = (key.parse::<u8>(), count(Some(entry))) {
                    levels.insert(level, n);
                }
            }
        }
        _ => {}
    }
    levels
}

fn slots(stats: Option<&Value>, resources: Option<&Value>) -> Vec<SlotView> {
    let maximum = by_level(
        stats
            .and_then(|stats| stats.get("spellcasting"))
            .and_then(|casting| casting.get("slots_max")),
    );
    let left = by_level(resources.and_then(|res| res.get("slots")));
    let whole = |n: i64| u32::try_from(n.max(0)).unwrap_or(0);
    maximum
        .iter()
        .filter(|(_, maximum)| **maximum > 0)
        .map(|(level, maximum)| SlotView {
            level: *level,
            left: whole(left.get(level).copied().unwrap_or(0)),
            maximum: whole(*maximum),
        })
        .collect()
}

fn resource_title(id: &str) -> String {
    match id {
        "paladins_smite" => "Paladin's Smite".to_owned(),
        "monks_focus" => "Monk's Focus".to_owned(),
        "stone_endurance" => "Stone's Endurance".to_owned(),
        "dark_ones_own_luck" => "Dark One's Own Luck".to_owned(),
        other => title_words(other),
    }
}

fn uses(resources: Option<&Value>) -> Vec<UseView> {
    let Some(Value::Object(uses)) = resources.and_then(|res| res.get("uses")) else {
        return Vec::new();
    };
    let whole = |value: Option<&Value>| {
        count(value)
            .and_then(|n| u32::try_from(n.max(0)).ok())
            .unwrap_or(0)
    };
    let mut list: Vec<UseView> = uses
        .iter()
        .filter_map(|(id, pool)| {
            let maximum = whole(pool.get("max"));
            (maximum > 0).then(|| UseView {
                name: resource_title(id),
                left: whole(pool.get("left")),
                maximum,
            })
        })
        .collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list
}

/// The waiting hero's options, grouped, with its move squares on a map for its own turn.
fn offer(
    snapshot: &BattleSnapshot,
    waiting: &Waiting<'_>,
    fighter: &Fighter<'_>,
    fighters: &[Fighter<'_>],
    name_of: &dyn Fn(&str) -> String,
) -> Offer {
    let turn = snapshot.turn.as_ref();
    let reacting = turn
        .and_then(|turn| turn.get("pending"))
        .is_some_and(|_| actor(turn) == Some(waiting.id) && turn_active(turn) != Some(waiting.id));
    let mut groups: BTreeMap<OptionGroupKind, Vec<HandOption>> = BTreeMap::new();
    let mut steps: BTreeMap<(u16, u16), MapStep> = BTreeMap::new();
    for (place_index, option) in waiting.offered.iter().enumerate() {
        let Ok(index) = u32::try_from(place_index + 1) else {
            break;
        };
        let id = OptionId {
            stamp: waiting.stamp,
            index,
        };
        match place(option, name_of) {
            Placement::Move {
                col,
                row,
                cost_ft,
                drag,
                climb_ft,
                fall_ft,
            } => match steps.entry((col, row)) {
                Entry::Vacant(slot) => {
                    slot.insert(MapStep {
                        col,
                        row,
                        cost_ft,
                        option: id,
                        drag: drag.then_some(id),
                        climb_ft,
                        fall_ft,
                        words: move_words(cost_ft, climb_ft, fall_ft),
                    });
                }
                Entry::Occupied(mut slot) => {
                    let step = slot.get_mut();
                    if drag {
                        step.drag = Some(id);
                    } else {
                        step.option = id;
                        step.cost_ft = cost_ft;
                        step.climb_ft = climb_ft;
                        step.fall_ft = fall_ft;
                        step.words = move_words(cost_ft, climb_ft, fall_ft);
                    }
                }
            },
            Placement::Listed {
                group,
                label,
                detail,
            } => groups
                .entry(group)
                .or_default()
                .push(HandOption { id, label, detail }),
        }
    }
    let steps: Vec<MapStep> = steps.into_values().collect();
    Offer {
        kind: if reacting {
            OfferKind::Reaction
        } else {
            OfferKind::Turn
        },
        prompt: reacting.then(|| reaction_prompt(turn, name_of)).flatten(),
        groups: groups
            .into_iter()
            .map(|(kind, options)| OptionGroup { kind, options })
            .collect(),
        map: (!reacting).then(|| move_map(snapshot, fighter, fighters, steps)),
    }
}

fn turn_active(turn: Option<&Value>) -> Option<&str> {
    turn?.get("active")?.as_str()
}

/// What the paused move or action asks the reactor to answer.
fn reaction_prompt(turn: Option<&Value>, name_of: &dyn Fn(&str) -> String) -> Option<String> {
    let pending = turn?.get("pending")?;
    let offer = pending.get("offers")?.as_array()?.first()?;
    let subject = pending
        .get("mover")
        .and_then(Value::as_str)
        .or_else(|| {
            pending
                .get("interrupt")
                .and_then(|interrupt| interrupt.get("actor"))
                .and_then(Value::as_str)
        })
        .or_else(|| turn_active(turn))
        .map(name_of)?;
    let kind = offer
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default();
    Some(match kind {
        "opportunity" => format!("{subject} is leaving your reach."),
        "readied" => format!("{subject} comes within reach of your readied attack."),
        _ => {
            let answer = offer
                .get("feature")
                .or_else(|| offer.get("spell"))
                .and_then(Value::as_str)
                .unwrap_or(kind);
            format!(
                "{subject} is acting. You may answer with {}.",
                title_words(answer)
            )
        }
    })
}

/// The squares around `fighter` and its move squares, with the combatants standing there.
fn move_map(
    snapshot: &BattleSnapshot,
    fighter: &Fighter<'_>,
    fighters: &[Fighter<'_>],
    steps: Vec<MapStep>,
) -> MoveMap {
    let (cols, rows) = (snapshot.grid.cols, snapshot.grid.rows);
    let me = &fighter.view;
    let width = me.size.squares();
    let mut low = [
        me.col.saturating_sub(HAND_MAP_RADIUS_SQUARES),
        me.row.saturating_sub(HAND_MAP_RADIUS_SQUARES),
    ];
    let mut high = [
        me.col + width - 1 + HAND_MAP_RADIUS_SQUARES,
        me.row + width - 1 + HAND_MAP_RADIUS_SQUARES,
    ];
    for step in &steps {
        low = [
            low[0].min(step.col.saturating_sub(HAND_MAP_MARGIN_SQUARES)),
            low[1].min(step.row.saturating_sub(HAND_MAP_MARGIN_SQUARES)),
        ];
        high = [
            high[0].max(step.col + HAND_MAP_MARGIN_SQUARES),
            high[1].max(step.row + HAND_MAP_MARGIN_SQUARES),
        ];
    }
    let whole = cols <= HAND_MAP_WHOLE_SQUARES && rows <= HAND_MAP_WHOLE_SQUARES;
    let origin = if whole { [0, 0] } else { low };
    let end = if whole {
        [cols.saturating_sub(1), rows.saturating_sub(1)]
    } else {
        [
            high[0].min(cols.saturating_sub(1)),
            high[1].min(rows.saturating_sub(1)),
        ]
    };
    let inside = |col: u16, row: u16| {
        (origin[0]..=end[0]).contains(&col) && (origin[1]..=end[1]).contains(&row)
    };
    MoveMap {
        origin,
        cols: end[0].saturating_sub(origin[0]) + 1,
        rows: end[1].saturating_sub(origin[1]) + 1,
        blocked: snapshot
            .grid
            .blocked
            .iter()
            .filter(|square| inside(square.0, square.1))
            .map(|square| [square.0, square.1])
            .collect(),
        steps,
        figures: fighters
            .iter()
            .filter(|other| {
                !other
                    .view
                    .conditions
                    .iter()
                    .any(|condition| condition == "dead")
            })
            .filter(|other| {
                let size = other.view.size.squares();
                (0..size)
                    .any(|dc| (0..size).any(|dr| inside(other.view.col + dc, other.view.row + dr)))
            })
            .map(|other| MapFigure {
                id: other.view.id.clone(),
                name: other.view.name.clone(),
                side: hand_side(other.view.side),
                col: other.view.col,
                row: other.view.row,
                squares: other.view.size.squares(),
                is_self: other.view.id == me.id,
                is_down: other.view.hit_points <= 0,
            })
            .collect(),
    }
}
