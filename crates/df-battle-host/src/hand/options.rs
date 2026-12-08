//! One offered action of the rules' legal list (`rules.legal_actions`, `rules/actions.lua`) in a
//! player's words, and where the phone shows it. Fields are the rules'; an option whose kind has no
//! words of its own is shown by its kind and stays playable.
use df_battle_hand::wire::OptionGroupKind;
use serde_json::Value;

use crate::feed::title_words;

/// Where an option goes on the phone.
#[derive(Clone, Debug, PartialEq)]
pub enum Placement {
    /// A move: a square on the map. `drag` is the variant dragging the hero's grapples.
    /// `climb_ft` adds up the rules' `climb_ft` of its path's steps; `fall_ft` is the fall that
    /// ends it, when one does.
    Move {
        col: u16,
        row: u16,
        cost_ft: u32,
        drag: bool,
        climb_ft: u32,
        fall_ft: Option<u32>,
    },
    /// A button in a group.
    Listed {
        group: OptionGroupKind,
        label: String,
        detail: Option<String>,
    },
}

fn text<'a>(option: &'a Value, key: &str) -> Option<&'a str> {
    option.get(key).and_then(Value::as_str)
}

fn flag(option: &Value, key: &str) -> bool {
    option.get(key).and_then(Value::as_bool) == Some(true)
}

fn number(option: &Value, key: &str) -> Option<i64> {
    option.get(key).and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_f64().map(|n| n.round() as i64))
    })
}

/// The group of an option that costs an Action unless it says otherwise.
fn action_group(option: &Value) -> OptionGroupKind {
    if flag(option, "reaction") {
        OptionGroupKind::Reaction
    } else if flag(option, "bonus_action") {
        OptionGroupKind::BonusAction
    } else {
        OptionGroupKind::Action
    }
}

/// Where `option` goes and its words; `name_of` turns a combatant id into its name.
pub fn place(option: &Value, name_of: &dyn Fn(&str) -> String) -> Placement {
    let kind = text(option, "kind").unwrap_or_default();
    let target = || text(option, "target").map(name_of);
    let listed = |group, label: String, detail: Option<String>| Placement::Listed {
        group,
        label,
        detail,
    };
    match kind {
        "move" => Placement::Move {
            col: square_number(option, "col"),
            row: square_number(option, "row"),
            cost_ft: number(option, "cost")
                .and_then(|cost| u32::try_from(cost).ok())
                .unwrap_or(0),
            drag: option.get("drag").is_some(),
            climb_ft: option
                .get("path")
                .and_then(Value::as_array)
                .map_or(0, |path| {
                    path.iter()
                        .filter_map(|step| number(step, "climb_ft"))
                        .filter_map(|feet| u32::try_from(feet).ok())
                        .sum()
                }),
            fall_ft: number(option, "fall_ft").and_then(|feet| u32::try_from(feet).ok()),
        },
        "attack" => attack(option, name_of),
        "opportunity" | "readied" => listed(
            OptionGroupKind::Reaction,
            format!(
                "{} with {}",
                if kind == "opportunity" {
                    "Opportunity attack"
                } else {
                    "Readied attack"
                },
                weapon_words(option)
            ),
            target().map(|target| format!("at {target}")),
        ),
        "decline" => listed(OptionGroupKind::Reaction, "Let it pass".to_owned(), None),
        "end_turn" => listed(OptionGroupKind::Turn, "End turn".to_owned(), None),
        "grapple" => listed(
            OptionGroupKind::Attack,
            format!("Grapple {}", target().unwrap_or_default()),
            Some("Unarmed Strike".to_owned()),
        ),
        "shove" => {
            let how = if text(option, "shove") == Some("push") {
                "5 ft away"
            } else {
                "prone"
            };
            listed(
                OptionGroupKind::Attack,
                format!("Shove {} {how}", target().unwrap_or_default()),
                Some("Unarmed Strike".to_owned()),
            )
        }
        "cast" => cast(option, name_of),
        "feature" => feature(option, name_of),
        "help" => listed(
            OptionGroupKind::Action,
            format!("Help against {}", target().unwrap_or_default()),
            Some("an ally's next attack has Advantage".to_owned()),
        ),
        "stabilize" | "medicine" => listed(
            OptionGroupKind::Action,
            format!("Stabilize {}", target().unwrap_or_default()),
            None,
        ),
        "wake" => listed(
            OptionGroupKind::Action,
            format!("Wake {}", target().unwrap_or_default()),
            None,
        ),
        "detach" => listed(
            OptionGroupKind::Action,
            format!("Pull off {}", target().unwrap_or_default()),
            None,
        ),
        "ready" => listed(
            OptionGroupKind::Action,
            format!("Ready {}", weapon_words(option)),
            Some("strike a foe that enters your reach".to_owned()),
        ),
        "stand" => listed(
            OptionGroupKind::Action,
            "Stand up".to_owned(),
            Some("half your speed".to_owned()),
        ),
        "drop_prone" => listed(OptionGroupKind::Action, "Drop prone".to_owned(), None),
        "dash" | "disengage" | "dodge" | "hide" | "search" | "escape" => listed(
            action_group(option),
            title_words(kind),
            Some(cost_words(option).to_owned()),
        ),
        other => listed(action_group(option), title_words(other), target()),
    }
}

fn square_number(option: &Value, key: &str) -> u16 {
    number(option, key)
        .and_then(|n| u16::try_from(n).ok())
        .unwrap_or(0)
}

fn cost_words(option: &Value) -> &'static str {
    if flag(option, "bonus_action") {
        "Bonus Action"
    } else {
        "Action"
    }
}

fn weapon_words(option: &Value) -> String {
    text(option, "name")
        .map(str::to_owned)
        .or_else(|| {
            text(option, "attack")
                .or_else(|| text(option, "weapon"))
                .map(title_words)
        })
        .unwrap_or_else(|| "a weapon".to_owned())
}

fn attack(option: &Value, name_of: &dyn Fn(&str) -> String) -> Placement {
    let target = text(option, "target").map(name_of).unwrap_or_default();
    // A ranged attack with a melee weapon (one with a reach) is a throw.
    let label = if flag(option, "cleave") {
        format!("Cleave into {target} with {}", weapon_words(option))
    } else if flag(option, "ranged") && number(option, "reach").is_some() {
        format!("Throw {} at {target}", weapon_words(option))
    } else {
        format!("{} at {target}", weapon_words(option))
    };
    let mut facts = Vec::new();
    if let Some(distance) = number(option, "distance") {
        facts.push(format!("{distance} ft"));
    }
    if flag(option, "ranged") {
        facts.push("ranged".to_owned());
    }
    match (flag(option, "advantage"), flag(option, "disadvantage")) {
        (true, false) => facts.push("Advantage".to_owned()),
        (false, true) => facts.push("Disadvantage".to_owned()),
        _ => {}
    }
    if let Some(cover) = text(option, "cover").filter(|cover| *cover != "none") {
        facts.push(format!("{} cover", cover.replace('_', "-")));
    }
    if flag(option, "light") {
        facts.push(if flag(option, "bonus_action") {
            "Light weapon, Bonus Action".to_owned()
        } else {
            "Light weapon, Nick".to_owned()
        });
    }
    let group = if flag(option, "light") && flag(option, "bonus_action") {
        OptionGroupKind::BonusAction
    } else {
        OptionGroupKind::Attack
    };
    Placement::Listed {
        group,
        label,
        detail: (!facts.is_empty()).then(|| facts.join(", ")),
    }
}

fn cast(option: &Value, name_of: &dyn Fn(&str) -> String) -> Placement {
    let spell = text(option, "spell").map(title_words).unwrap_or_default();
    let targets: Vec<String> = option
        .get("targets")
        .and_then(Value::as_array)
        .map(|targets| {
            targets
                .iter()
                .filter_map(Value::as_str)
                .map(name_of)
                .collect()
        })
        .unwrap_or_default();
    let aim = if !targets.is_empty() {
        format!(" on {}", targets.join(" and "))
    } else if let Some(target) = text(option, "target") {
        format!(" on {}", name_of(target))
    } else if let Some(point) = option.get("point") {
        format!(
            " at square {}, {}",
            square_number(point, "col"),
            square_number(point, "row")
        )
    } else {
        String::new()
    };
    let mut facts = Vec::new();
    match number(option, "level") {
        Some(0) | None => facts.push("cantrip".to_owned()),
        Some(level) if flag(option, "free") => facts.push(format!("level {level}, free use")),
        Some(level) => facts.push(format!("level {level} slot")),
    }
    if let Some(affects) = option.get("affects") {
        let count = |key: &str| {
            affects
                .get(key)
                .and_then(Value::as_array)
                .map_or(0, Vec::len)
        };
        let (foes, allies) = (count("foes"), count("allies"));
        if foes + allies > 0 {
            facts.push(format!(
                "catches {foes} {} and {allies} {}",
                if foes == 1 { "foe" } else { "foes" },
                if allies == 1 { "ally" } else { "allies" }
            ));
        }
    }
    if flag(option, "bonus_action") {
        facts.push("Bonus Action".to_owned());
    }
    let group = if flag(option, "reaction") {
        OptionGroupKind::Reaction
    } else {
        OptionGroupKind::Cast
    };
    Placement::Listed {
        group,
        label: format!("{spell}{aim}"),
        detail: Some(facts.join(", ")),
    }
}

fn feature(option: &Value, name_of: &dyn Fn(&str) -> String) -> Placement {
    let mut label = text(option, "feature").map(title_words).unwrap_or_default();
    if let Some(choice) = text(option, "option") {
        label.push_str(&format!(": {}", title_words(choice)));
    }
    if let Some(target) = text(option, "target") {
        label.push_str(&format!(" on {}", name_of(target)));
    }
    let group = if flag(option, "reaction") {
        OptionGroupKind::Reaction
    } else if flag(option, "bonus_action") {
        OptionGroupKind::BonusAction
    } else {
        OptionGroupKind::Feature
    };
    let detail = number(option, "uses").map(|uses| match uses {
        1 => "uses 1 charge".to_owned(),
        uses => format!("uses {uses} charges"),
    });
    Placement::Listed {
        group,
        label,
        detail,
    }
}
