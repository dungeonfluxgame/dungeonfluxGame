//! Battle feed events as lines of text for the page. The events and their payloads are the Lua
//! rules' (`assets/battle/rules/`, emitted through `host.event`); the known ones are written out in
//! words here, the others by the rules' own words (`feed_words`).
use std::collections::BTreeMap;

use serde_json::Value;

use df_battle_script::{BattleSnapshot, FeedEvent};
use df_battlefield::wire::{AreaView, CoverView, CueKind, CueView, DataFailureView};

/// Events the feed leaves out: internal turn/window markers the next line already implies.
pub const HIDDEN_EVENTS: &[&str] = &["turn_end", "legendary_window"];

/// Payload fields naming the combatant an event is by, the first present one counting.
const ACTOR_FIELDS: &[&str] = &["attacker", "caster", "mover", "who", "source", "reactor"];

/// Borrowed actor id from `payload`, when a field names one.
pub(crate) fn actor_str(payload: &Value) -> Option<&str> {
    ACTOR_FIELDS
        .iter()
        .find_map(|key| payload.get(*key).and_then(Value::as_str))
}

/// The combatant `payload`'s event is by, when a field names one.
pub fn actor_of(payload: &Value) -> Option<String> {
    actor_str(payload).map(str::to_owned)
}

/// Borrowed target id from `payload`, when it names one.
pub(crate) fn target_str(payload: &Value) -> Option<&str> {
    payload.get("target").and_then(Value::as_str)
}

/// The combatant `payload`'s event is aimed at, when it names one.
pub fn target_of(payload: &Value) -> Option<String> {
    target_str(payload).map(str::to_owned)
}

/// The squares of a move's `path` (`[{col, row, ...}]`), in order; squares that are not on the grid
/// are skipped.
pub fn path_of(payload: &Value) -> Vec<[u16; 2]> {
    let number = |square: &Value, key: &str| {
        square
            .get(key)
            .and_then(Value::as_u64)
            .and_then(|n| u16::try_from(n).ok())
    };
    payload
        .get("path")
        .and_then(Value::as_array)
        .map(|path| {
            path.iter()
                .filter_map(|square| Some([number(square, "col")?, number(square, "row")?]))
                .collect()
        })
        .unwrap_or_default()
}

/// The event an attack roll is, with its target and `cover` in its payload.
pub const ATTACK_EVENT: &str = "attack_roll";
/// The event a cast spell is, with its `targets` in its payload.
pub(crate) const SPELL_EVENT: &str = "spell_cast";
/// The events after which an attack roll no longer belongs to the spell cast before it.
pub const CAST_ENDS: &[&str] = &[SPELL_EVENT, "turn_start"];
/// The event damage dealt is, with its `target` and `parts = {{type, ...}}`.
pub(crate) const DAMAGE_EVENT: &str = "damage";
/// A stat-block action that is not an attack roll (a breath, a spit), with its `area` or
/// `targets`.
const MONSTER_ACTION_EVENT: &str = "monster_action";

/// The event a data file that failed to load is, with its `file` and `error` in its payload.
const SLICE_FAILED_EVENT: &str = "data_slice_failed";

/// The data files of one battle that failed to load and still stand. A failure is current from
/// its `data_slice_failed` event until the battle starts again (its feed counts from 1 again) or a
/// later live reload ends without an error.
#[derive(Debug, Default)]
pub struct SliceFailures {
    /// The newest feed event read.
    seen_seq: u64,
    /// The reload count when the newest failure was read.
    reloads_at_failure: u64,
    /// The error of each failed file, by file.
    failures: BTreeMap<String, String>,
}

impl SliceFailures {
    /// Reads `snapshot`'s new events and reload status, and returns the failures that stand.
    pub fn update(&mut self, snapshot: &BattleSnapshot) -> Vec<DataFailureView> {
        let newest = snapshot.feed.last().map_or(0, |event| event.seq);
        if newest < self.seen_seq {
            *self = Self::default();
        }
        for event in snapshot
            .feed
            .iter()
            .filter(|event| event.seq > self.seen_seq && event.name == SLICE_FAILED_EVENT)
        {
            let text = |key: &str| {
                event
                    .payload
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            self.failures.insert(text("file"), text("error"));
            self.reloads_at_failure = snapshot.reload.count;
        }
        self.seen_seq = self.seen_seq.max(newest);
        if snapshot.reload.count > self.reloads_at_failure && snapshot.reload.error.is_none() {
            self.failures.clear();
        }
        self.failures
            .iter()
            .map(|(file, error)| DataFailureView {
                file: file.clone(),
                error: error.clone(),
            })
            .collect()
    }
}

/// One line of fire of an event, before the caller fills in the cover the payload does not give.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AimedShot {
    pub target: String,
    /// `None` when the payload gives none, for the caller to work out from the grid.
    pub cover: Option<CoverView>,
    /// Whether the attack hit, when an attack roll decided it.
    pub hit: Option<bool>,
    pub critical: bool,
}

/// The lines of fire of event `name`: each combatant aimed at, with the cover and the hit the
/// payload gives. An attack roll has its target, cover and hit; a spell its targets other than its
/// caster.
pub fn shots_of(name: &str, payload: &Value) -> Vec<AimedShot> {
    match name {
        ATTACK_EVENT => {
            let cover = payload
                .get("cover")
                .and_then(Value::as_str)
                .and_then(CoverView::from_key);
            target_of(payload)
                .map(|target| {
                    vec![AimedShot {
                        target,
                        cover,
                        hit: Some(bool_of(payload.get("hit"))),
                        critical: bool_of(payload.get("critical")),
                    }]
                })
                .unwrap_or_default()
        }
        // Each target's cover is the rules' (`covers`, by target id).
        SPELL_EVENT => {
            let caster = payload.get("caster").and_then(Value::as_str);
            let covers = payload.get("covers");
            payload
                .get("targets")
                .and_then(Value::as_array)
                .map(|targets| {
                    targets
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|target| Some(*target) != caster)
                        .map(|target| AimedShot {
                            target: target.to_owned(),
                            cover: covers
                                .and_then(|covers| covers.get(target))
                                .and_then(Value::as_str)
                                .and_then(CoverView::from_key),
                            hit: None,
                            critical: false,
                        })
                        .collect()
                })
                .unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// What event `name` with `payload` looks like on the battlefield, for the page's effects; `None`
/// for an event with nothing to show. `later` are the events after it in the feed: an attack roll,
/// a spell or an action that names no damage type takes the one of the damage it deals there, and
/// a spell whose attack rolls follow is only its casting.
pub fn cue_of(name: &str, payload: &Value, later: &[&FeedEvent]) -> Option<CueView> {
    let text = |key: &str| payload.get(key).and_then(Value::as_str).map(str::to_owned);
    let named_type =
        || text("damage_type").or_else(|| area_of(payload).and_then(|area| area.damage_type));
    let cue = |kind: CueKind| CueView {
        kind,
        spell: text("spell"),
        attack: None,
        damage_type: None,
        condition: None,
        from: None,
        to: None,
        thrown: false,
        heavy: false,
        feature: None,
    };
    match name {
        ATTACK_EVENT => {
            let kind = if payload.get("mode").and_then(Value::as_str) == Some("melee") {
                CueKind::Melee
            } else {
                CueKind::Ranged
            };
            let target = target_str(payload);
            Some(CueView {
                attack: text("attack"),
                damage_type: named_type()
                    .or_else(|| damage_type_after(later, target, &[ATTACK_EVENT])),
                thrown: bool_of(payload.get("thrown")),
                heavy: bool_of(payload.get("heavy")),
                ..cue(kind)
            })
        }
        SPELL_EVENT => {
            let actor = actor_str(payload);
            let rolled = later
                .iter()
                .take_while(|event| !CAST_ENDS.contains(&event.name.as_str()))
                .any(|event| event.name == ATTACK_EVENT && actor_str(&event.payload) == actor);
            let aimed = !shots_of(name, payload).is_empty();
            let kind = match (payload.get("area").is_some(), rolled, aimed) {
                (true, _, _) => CueKind::Area,
                (false, true, _) | (false, false, false) => CueKind::Caster,
                (false, false, true) => CueKind::Target,
            };
            Some(CueView {
                damage_type: named_type().or_else(|| damage_type_after(later, None, &[])),
                ..cue(kind)
            })
        }
        MONSTER_ACTION_EVENT => {
            let kind = if payload.get("area").is_some() {
                CueKind::Area
            } else {
                CueKind::Target
            };
            Some(CueView {
                attack: text("action"),
                damage_type: named_type().or_else(|| damage_type_after(later, None, &[])),
                ..cue(kind)
            })
        }
        "condition_added" => Some(CueView {
            condition: text("condition"),
            ..cue(CueKind::Condition)
        }),
        "teleport" => Some(CueView {
            from: payload.get("from").and_then(grid_square),
            to: payload.get("to").and_then(grid_square),
            ..cue(CueKind::Teleport)
        }),
        "summoned" => Some(CueView {
            to: payload.get("at").and_then(grid_square),
            ..cue(CueKind::Summon)
        }),
        "zone_created" => Some(CueView {
            damage_type: named_type(),
            ..cue(CueKind::Zone)
        }),
        // The class and species features' events the effect library has a look for (its
        // `features` keys, `crate::vfx::feature_events`): each is by its `who` and, when its
        // payload names one, at its `target`.
        _ if crate::vfx::feature_events().contains(name) => Some(CueView {
            spell: None,
            damage_type: text("type"),
            feature: Some(name.to_owned()),
            ..cue(if target_str(payload).is_some() {
                CueKind::Target
            } else {
                CueKind::Caster
            })
        }),
        _ => None,
    }
}

/// The type of the first damage part dealt in `later` (to `target` when one is given), before the
/// next event that starts something else: a cast, a turn, or one of `also_ends`.
fn damage_type_after(
    later: &[&FeedEvent],
    target: Option<&str>,
    also_ends: &[&str],
) -> Option<String> {
    later
        .iter()
        .take_while(|event| {
            !CAST_ENDS.contains(&event.name.as_str()) && !also_ends.contains(&event.name.as_str())
        })
        .filter(|event| event.name == DAMAGE_EVENT)
        .filter(|event| target.is_none() || target_str(&event.payload) == target)
        .find_map(|event| {
            event
                .payload
                .get("parts")
                .and_then(Value::as_array)?
                .iter()
                .find_map(|part| part.get("type").and_then(Value::as_str))
                .map(str::to_owned)
        })
}

/// A square `{col, row}` of the grid, as (col, row).
fn grid_square(value: &Value) -> Option<[u16; 2]> {
    let number = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_u64)
            .and_then(|n| u16::try_from(n).ok())
    };
    Some([number("col")?, number("row")?])
}

/// The area of effect in `payload` (`area = { shape, origin = {col, row, h}, size_ft, squares =
/// {{col, row}, ...} }`, its damage type from `damage_type` beside or inside it); `None` without
/// one or when its shape or origin is missing. Squares off the grid's numbers are skipped.
pub fn area_of(payload: &Value) -> Option<AreaView> {
    let area = payload.get("area")?;
    let square = |value: &Value| {
        let number = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_u64)
                .and_then(|n| u16::try_from(n).ok())
        };
        Some([number("col")?, number("row")?])
    };
    let origin = area.get("origin")?;
    let damage_type = |value: &Value| {
        value
            .get("damage_type")
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    Some(AreaView {
        shape: area.get("shape")?.as_str()?.to_owned(),
        origin: square(origin)?,
        origin_h_m: origin.get("h").and_then(Value::as_f64).unwrap_or(0.0) as f32,
        size_ft: area
            .get("size_ft")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0),
        squares: area
            .get("squares")
            .and_then(Value::as_array)
            .map(|squares| squares.iter().filter_map(square).collect())
            .unwrap_or_default(),
        damage_type: damage_type(area).or_else(|| damage_type(payload)),
    })
}

/// The line for event `name` with `payload`; `name_of` turns a combatant id into its name.
pub fn describe(name: &str, payload: &Value, name_of: &dyn Fn(&str) -> String) -> String {
    let field = |key: &str| payload.get(key).filter(|value| !value.is_null());
    let text = |key: &str| field(key).map_or_else(String::new, plain);
    let who = |key: &str| {
        field(key)
            .and_then(Value::as_str)
            .map_or_else(|| text(key), name_of)
    };
    match name {
        "attack_roll" => {
            let verdict = match (bool_of(field("hit")), bool_of(field("critical"))) {
                (true, true) => "critical hit",
                (true, false) => "hit",
                _ => "miss",
            };
            let mode = roll_mode(&text("roll_mode"));
            format!(
                "{} attacks {} with {}: d20 {}{mode} kept {} {} = {} vs AC {} - {verdict}",
                who("attacker"),
                who("target"),
                text("name"),
                text("faces"),
                text("kept"),
                signed(field("bonus")),
                text("total"),
                text("ac"),
            )
        }
        "damage" => {
            let parts: Vec<String> = field("parts")
                .and_then(Value::as_array)
                .map(|parts| parts.iter().map(damage_part).collect())
                .unwrap_or_default();
            let critical = if bool_of(field("critical")) {
                " (critical)"
            } else {
                ""
            };
            format!(
                "{} takes {}{critical}: {} - HP {} -> {}",
                who("target"),
                text("total"),
                parts.join(", "),
                text("hp_before"),
                text("hp_after"),
            )
        }
        "move" => {
            let climbed: f64 = field("path")
                .and_then(Value::as_array)
                .map(|path| {
                    path.iter()
                        .filter_map(|square| square.get("climb_ft").and_then(Value::as_f64))
                        .sum()
                })
                .unwrap_or(0.0);
            let climbing = if climbed > 0.0 {
                format!(", climbing {} ft", climbed.round())
            } else {
                String::new()
            };
            format!("{} moves {} ft{climbing}", who("who"), text("cost_ft"))
        }
        // Prone is worded by its own `condition_added` line, which a creature killed by the
        // fall never gets.
        "fell" if bool_of(field("soft_landing")) => {
            format!("{} falls {} ft and lands softly", who("who"), text("feet"))
        }
        "fell" => format!("{} falls {} ft", who("who"), text("feet")),
        "move_cancelled" => format!("{} stops moving", who("who")),
        "death_save" => format!(
            "{} death save: d20 {} - {} ({} successes, {} failures)",
            who("who"),
            text("kept"),
            text("result").replace('_', " "),
            text("successes"),
            text("failures"),
        ),
        "died" => format!("{} dies", who("who")),
        "spell_cast" => {
            let slot = match field("level").and_then(Value::as_i64) {
                Some(0) | None => "cantrip".to_owned(),
                Some(level) => match field("slots_left") {
                    Some(left) => format!("level {level} slot, {} left", plain(left)),
                    None => format!("level {level}"),
                },
            };
            let slot = match field("uses_left") {
                Some(left) => format!("{slot}, free use, {} left", plain(left)),
                None => slot,
            };
            let targets: Vec<String> = field("targets")
                .and_then(Value::as_array)
                .map(|targets| {
                    targets
                        .iter()
                        .map(|target| target.as_str().map_or_else(|| plain(target), name_of))
                        .collect()
                })
                .unwrap_or_default();
            let on = if targets.is_empty() {
                String::new()
            } else {
                format!(" on {}", targets.join(", "))
            };
            format!("{} casts {} ({slot}){on}", who("caster"), text("name"))
        }
        "legendary_action" => {
            let label = field("name")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| title_words(&text("legendary")));
            let left = field("uses_left")
                .map(|n| format!(" ({} left)", plain(n)))
                .unwrap_or_default();
            format!("{} uses Legendary Action: {label}{left}", who("who"))
        }
        "monster_action" => {
            let label = field("name")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| title_words(&text("action")));
            let targets: Vec<String> = field("targets")
                .and_then(Value::as_array)
                .map(|targets| {
                    targets
                        .iter()
                        .map(|target| target.as_str().map_or_else(|| plain(target), name_of))
                        .collect()
                })
                .unwrap_or_default();
            let on = if targets.is_empty() {
                String::new()
            } else {
                format!(" on {}", targets.join(", "))
            };
            format!("{} uses {label}{on}", who("who"))
        }
        "healed" => {
            let spell =
                field("spell").map_or_else(String::new, |spell| format!(" ({})", plain(spell)));
            let mut roll =
                field("faces").map_or_else(String::new, |faces| format!(": {}", plain(faces)));
            for key in ["modifier", "disciple_of_life"] {
                if let Some(bonus) = field(key)
                    .and_then(Value::as_i64)
                    .filter(|bonus| *bonus != 0)
                {
                    roll.push_str(&format!(" {bonus:+}"));
                }
            }
            format!(
                "{} regains {} HP{spell}{roll} - HP {} -> {}",
                who("who"),
                text("amount"),
                text("hp_before"),
                text("hp_after"),
            )
        }
        "sneak_attack" => {
            let strike = field("cunning_strike").map_or_else(String::new, |chosen| {
                let chosen = plain(chosen);
                let named: Vec<String> = chosen.split(',').map(title_words).collect();
                format!(", Cunning Strike: {}", named.join(", "))
            });
            format!(
                "{} lands a Sneak Attack on {}{strike}",
                who("who"),
                who("target")
            )
        }
        "temp_hp" => {
            let source = field("source").map_or_else(String::new, |source| {
                format!(" ({})", title_words(&plain(source)))
            });
            match text("kept").as_str() {
                "old" => format!(
                    "{} keeps {} temporary HP{source}, more than the {} offered",
                    who("who"),
                    text("before"),
                    text("offered"),
                ),
                _ => format!("{} has {} temporary HP{source}", who("who"), text("after")),
            }
        }
        "reaction_offer" => format!(
            "{} can make {} on {}",
            who("reactor"),
            reaction_words(&text("reaction")),
            who("mover"),
        ),
        "opportunity_attack" => format!(
            "{} makes an opportunity attack on {}",
            who("reactor"),
            who("target")
        ),
        "readied_attack" => format!(
            "{} makes its readied attack on {}",
            who("reactor"),
            who("target")
        ),
        "turn_start" => format!("{}'s turn", who("who")),
        "round_start" => format!("— Round {} —", text("round")),
        SLICE_FAILED_EVENT => format!(
            "Data file {} failed to load: {}",
            text("file"),
            text("error")
        ),
        "saving_throw" => {
            let verdict = if bool_of(field("success")) {
                "success"
            } else {
                "failure"
            };
            let reason = field("reason")
                .and_then(Value::as_str)
                .map_or_else(String::new, |reason| {
                    format!(" against {}", title_words(reason))
                });
            let mut roll = format!("d20 {}{}", text("faces"), roll_mode(&text("mode")));
            if field("faces")
                .and_then(Value::as_array)
                .is_some_and(|faces| faces.len() > 1)
            {
                roll.push_str(&format!(" kept {}", text("kept")));
            }
            roll.push_str(&format!(" {}", signed(field("bonus"))));
            for (key, words) in [
                ("cover_bonus", "cover"),
                ("exhaustion_penalty", "exhaustion"),
            ] {
                if let Some(extra) = field(key)
                    .and_then(Value::as_i64)
                    .filter(|extra| *extra != 0)
                {
                    roll.push_str(&format!(" {extra:+} {words}"));
                }
            }
            format!(
                "{} makes a {} save{reason}: {roll} = {} vs DC {} - {verdict}",
                who("who"),
                text("ability").to_uppercase(),
                text("total"),
                text("dc"),
            )
        }
        "initiative" => {
            let surprised = if bool_of(field("surprised")) {
                " (surprised)"
            } else {
                ""
            };
            format!(
                "{} rolls initiative: d20 {}{}{surprised} {} = {}",
                who("who"),
                text("faces"),
                roll_mode(&text("mode")),
                signed(field("bonus")),
                text("total"),
            )
        }
        "battle_start" => format!(
            "The battle begins - heroes: {}, foes: {}, {} light",
            text("heroes"),
            text("monsters"),
            text("lighting"),
        ),
        "action_surge" => format!(
            "{} uses Action Surge ({} left)",
            who("who"),
            text("uses_left")
        ),
        "dash" => format!(
            "{} dashes ({}): {} ft of movement left",
            who("who"),
            text("cost").replace('_', " "),
            text("remaining_ft"),
        ),
        "disengage" => format!(
            "{} disengages ({})",
            who("who"),
            text("cost").replace('_', " ")
        ),
        "stand" => format!(
            "{} stands up ({} ft): {} ft of movement left",
            who("who"),
            text("cost_ft"),
            text("remaining_ft"),
        ),
        "bardic_inspiration" => format!(
            "{} gives {} Bardic Inspiration (d{}, {} left)",
            who("who"),
            who("target"),
            text("sides"),
            text("uses_left"),
        ),
        "mastery" => format!(
            "{} uses the {} mastery on {}",
            who("who"),
            title_words(&text("mastery")),
            who("target"),
        ),
        "savage_attacker" => {
            let rolls = |key: &str| field(key).map_or_else(String::new, plain);
            let kept_key = if text("kept") == "second" {
                "second"
            } else {
                "first"
            };
            let kept: i64 = field(kept_key)
                .and_then(Value::as_array)
                .map(|faces| faces.iter().filter_map(Value::as_i64).sum())
                .unwrap_or(0);
            format!(
                "{} Savage Attacker: rolled {} and {}, kept {kept}",
                who("who"),
                rolls("first"),
                rolls("second"),
            )
        }
        "ability_check" => {
            let skill = field("skill").map_or_else(
                || text("ability").to_uppercase(),
                |skill| title_words(&plain(skill)),
            );
            let against =
                field("dc").map_or_else(String::new, |dc| format!(" vs DC {}", plain(dc)));
            format!(
                "{} makes a {skill} check: d20 {} {} = {}{against}",
                who("who"),
                text("kept"),
                signed(field("bonus")),
                text("total"),
            )
        }
        // `success` is the grappler's or shover's: the target failed its save.
        "grapple" if bool_of(field("success")) => {
            format!("{} grapples {}", who("who"), who("target"))
        }
        "grapple" => format!("{} slips {}'s grapple", who("target"), who("who")),
        "shove" if bool_of(field("success")) => format!(
            "{} shoves {}{}",
            who("who"),
            who("target"),
            if text("shove") == "push" {
                " back"
            } else {
                " to the ground"
            },
        ),
        "shove" => format!(
            "{} stands firm against {}'s shove",
            who("target"),
            who("who")
        ),
        _ => crate::feed_words::worded(name, payload, name_of),
    }
}

/// A d20 roll's mode as the line shows it: nothing when normal, else in brackets.
fn roll_mode(mode: &str) -> String {
    match mode {
        "" | "normal" => String::new(),
        mode => format!(" ({mode})"),
    }
}

/// A rules id such as `sacred_flame` as display words: "Sacred Flame".
pub(crate) fn title_words(id: &str) -> String {
    id.split('_')
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut letters = word.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A reaction kind in words: `opportunity` as "an opportunity attack", others by their name.
fn reaction_words(kind: &str) -> String {
    match kind {
        "opportunity" => "an opportunity attack".to_owned(),
        "readied" => "its readied attack".to_owned(),
        other => format!("a {} reaction", other.replace('_', " ")),
    }
}

fn bool_of(value: Option<&Value>) -> bool {
    value.and_then(Value::as_bool).unwrap_or(false)
}

/// A number with its sign (`+5`, `-1`), or the value as it is.
fn signed(value: Option<&Value>) -> String {
    match value.and_then(Value::as_i64) {
        Some(number) => format!("{number:+}"),
        None => value.map_or_else(String::new, plain),
    }
}

/// One damage part: its dice and faces with the bonus (`1d6 [4] +3 = 7 piercing`), or its
/// total, and, when a defense changed it, `-> taken (defense)`.
fn damage_part(part: &Value) -> String {
    let text = |key: &str| part.get(key).filter(|value| !value.is_null()).map(plain);
    let total = text("total").unwrap_or_default();
    let kind = text("type").unwrap_or_default();
    let rolled = match (text("dice"), part.get("faces")) {
        (Some(dice), Some(faces)) => {
            let bonus = part
                .get("bonus")
                .and_then(Value::as_i64)
                .filter(|bonus| *bonus != 0)
                .map_or_else(String::new, |bonus| format!(" {bonus:+}"));
            format!("{dice} {}{bonus} = {total}", plain(faces))
        }
        _ => total.clone(),
    };
    match (text("taken"), text("defense")) {
        (Some(taken), Some(defense)) if taken != total => {
            format!("{rolled} {kind} -> {taken} ({defense})")
        }
        _ => format!("{rolled} {kind}"),
    }
}

/// A value as text: strings bare, lists as `[a, b]`, anything else as JSON.
fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(plain).collect();
            format!("[{}]", items.join(", "))
        }
        other => other.to_string(),
    }
}
