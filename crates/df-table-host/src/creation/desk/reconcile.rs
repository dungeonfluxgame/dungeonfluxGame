//! Cross-slot build choice reconciliation for `apply_choose` (Standard Array remapping, Point Buy
//! budget tolerance while drafting, and background switch cascade reconciliation).

use df_playground::pages::creation::BuildChoose;
use df_rules::hero::{HeroBackground, HeroClass, build_groups, option_id};
use df_rules::local_journey::OriginFeat;
use df_rules::roll::Ability;
use df_table::creation::{CreationError, CreationTable, SeatCreation};
use df_table::identity::SeatId;

use crate::creation::rules::HeroRules;

use super::steps::{picker, transition_line};

const STANDARD_ARRAY_DESC: [u8; 6] = [15, 14, 13, 12, 10, 8];
const POINT_BUY_BUDGET: u16 = 27;

fn point_buy_cost(score: u8) -> Option<u16> {
    Some(match score {
        8 => 0,
        9 => 1,
        10 => 2,
        11 => 3,
        12 => 4,
        13 => 5,
        14 => 7,
        15 => 9,
        _ => return None,
    })
}

/// Whether `creation` currently uses Point Buy with all six scores set and total cost over the
/// SRD 5.2.1 27-point budget (still `Drafting`, never submittable until lowered).
fn is_point_buy_over_budget(creation: Option<&SeatCreation>) -> bool {
    let Some(creation) = creation else {
        return false;
    };
    let picks = creation.draft.picks();
    if picks.get("ability-method").map(String::as_str) != Some("point-buy") {
        return false;
    }
    let Some(total) = Ability::ALL
        .iter()
        .map(|ability| {
            picks
                .get(ability.key())
                .and_then(|raw| raw.parse::<u8>().ok())
                .and_then(point_buy_cost)
        })
        .sum::<Option<u16>>()
    else {
        return false;
    };
    total > POINT_BUY_BUDGET
}

/// When switching to `standard-array` from a non-standard distribution (e.g. Point Buy), remaps
/// the six abilities onto `[15, 14, 13, 12, 10, 8]` preserving the player's current relative
/// priority order (tie-breaking by the class's suggested array).
fn reconcile_standard_array(
    table: &mut CreationTable,
    seat: SeatId,
    lines: &mut Vec<String>,
) -> Result<(), CreationError> {
    let Some(creation) = table.seat(seat) else {
        return Ok(());
    };
    let picks = creation.draft.picks().clone();
    let current: Vec<(Ability, u8)> = Ability::ALL
        .iter()
        .map(|&ability| {
            let score = picks
                .get(ability.key())
                .and_then(|raw| raw.parse::<u8>().ok())
                .unwrap_or(0);
            (ability, score)
        })
        .collect();
    let mut sorted_scores: Vec<u8> = current.iter().map(|(_, score)| *score).collect();
    sorted_scores.sort_unstable();
    let mut expected = STANDARD_ARRAY_DESC.to_vec();
    expected.sort_unstable();
    if sorted_scores == expected {
        return Ok(());
    }
    let suggested = picks
        .get("class")
        .and_then(|id| HeroClass::from_key(&id.replace('-', "_")))
        .map(HeroClass::suggested_array)
        .unwrap_or(STANDARD_ARRAY_DESC);
    let mut ranked = current;
    ranked.sort_by_key(|(ability, score)| {
        (
            std::cmp::Reverse(*score),
            std::cmp::Reverse(suggested[ability.index()]),
            ability.index(),
        )
    });
    for ((ability, _), target) in ranked.into_iter().zip(STANDARD_ARRAY_DESC) {
        let value = target.to_string();
        let moved = table.choose(seat, ability.key(), &value, &HeroRules)?;
        lines.push(transition_line(&moved, Some(ability.key())));
    }
    Ok(())
}

/// Ensures `increase-two` and `increase-one` hold two distinct abilities allowed by the current
/// background whenever `ability-increase` is `two-and-one`.
fn reconcile_background_increases(
    table: &mut CreationTable,
    seat: SeatId,
    lines: &mut Vec<String>,
) -> Result<(), CreationError> {
    let Some(creation) = table.seat(seat) else {
        return Ok(());
    };
    let picks = creation.draft.picks().clone();
    if picks.get("ability-increase").map(String::as_str) != Some("two-and-one") {
        return Ok(());
    }
    let Some(srd) = picks
        .get("background")
        .and_then(|id| HeroBackground::from_key(&id.replace('-', "_")))
        .and_then(HeroBackground::srd)
    else {
        return Ok(());
    };
    let allowed: Vec<String> = srd
        .abilities
        .iter()
        .map(|ability| option_id(ability.key()))
        .collect();
    let two = picks.get("increase-two");
    let one = picks.get("increase-one");
    let valid = matches!(
        (two, one),
        (Some(t), Some(o)) if t != o && allowed.contains(t) && allowed.contains(o)
    );
    if valid {
        return Ok(());
    }
    let mut ranked = srd.abilities;
    ranked.sort_by_key(|ability| {
        let score = picks
            .get(ability.key())
            .and_then(|raw| raw.parse::<u8>().ok())
            .unwrap_or_default();
        std::cmp::Reverse(score)
    });
    let first = option_id(ranked[0].key());
    let second = option_id(ranked[1].key());
    let moved_two = table.choose(seat, "increase-two", &first, &HeroRules)?;
    lines.push(transition_line(&moved_two, Some("increase-two")));
    let moved_one = table.choose(seat, "increase-one", &second, &HeroRules)?;
    lines.push(transition_line(&moved_one, Some("increase-one")));
    Ok(())
}

/// Reconciles cross-slot picks (duplicate skills, duplicate Origin Feat, Magic Initiate spell
/// list, ability increases, Rogue expertise) after the player switches background, so changing
/// background never gets blocked by stale picks from the previous background.
fn reconcile_after_background_change(
    table: &mut CreationTable,
    seat: SeatId,
    lines: &mut Vec<String>,
) -> Result<(), CreationError> {
    reconcile_background_increases(table, seat, lines)?;
    let Some(creation) = table.seat(seat) else {
        return Ok(());
    };
    let picks = creation.draft.picks().clone();
    let Some(srd) = picks
        .get("background")
        .and_then(|id| HeroBackground::from_key(&id.replace('-', "_")))
        .and_then(HeroBackground::srd)
    else {
        return Ok(());
    };
    let bg_skills: Vec<String> = srd
        .skills
        .iter()
        .map(|skill| option_id(skill.key()))
        .collect();
    let skill_slots = [
        "class-skill-1",
        "class-skill-2",
        "class-skill-3",
        "class-skill-4",
        "human-skill",
        "elf-skill",
        "skilled-1",
        "skilled-2",
        "skilled-3",
    ];
    for slot in skill_slots {
        let Some(current) = table
            .seat(seat)
            .and_then(|c| c.draft.picks().get(slot).cloned())
        else {
            continue;
        };
        if !bg_skills.contains(&current) {
            continue;
        }
        let now_picks = table
            .seat(seat)
            .map(|c| c.draft.picks().clone())
            .unwrap_or_default();
        let groups = build_groups(&now_picks);
        let Some(group) = groups
            .iter()
            .find(|group| group.slots.iter().any(|asked| asked == slot))
        else {
            continue;
        };
        let mut taken: Vec<String> = bg_skills.clone();
        for other in skill_slots {
            if other != slot
                && let Some(val) = now_picks.get(other)
            {
                taken.push(val.clone());
            }
        }
        if let Some(replacement) = group
            .options
            .iter()
            .map(|option| option.id.clone())
            .find(|id| !taken.contains(id))
        {
            let moved = table.choose(seat, slot, &replacement, &HeroRules)?;
            lines.push(transition_line(&moved, Some(slot)));
        } else {
            let moved = table.clear(seat, slot, &HeroRules)?;
            lines.push(transition_line(&moved, Some(slot)));
        }
    }
    // Reconcile Human Versatile feat if it now duplicates the background's non-repeatable feat.
    if srd.feat != OriginFeat::Skilled {
        let bg_feat_id = option_id(srd.feat.key());
        let versatile = table
            .seat(seat)
            .and_then(|c| c.draft.picks().get("versatile").cloned());
        if versatile.as_deref() == Some(bg_feat_id.as_str()) {
            let now_picks = table
                .seat(seat)
                .map(|c| c.draft.picks().clone())
                .unwrap_or_default();
            if let Some(replacement) = build_groups(&now_picks)
                .into_iter()
                .find(|group| group.id == "versatile")
                .and_then(|group| {
                    group
                        .options
                        .into_iter()
                        .map(|option| option.id)
                        .find(|id| *id != bg_feat_id)
                })
            {
                let moved = table.choose(seat, "versatile", &replacement, &HeroRules)?;
                lines.push(transition_line(&moved, Some("versatile")));
            }
        }
    }
    // Reconcile Versatile Magic Initiate spell list if it now matches the background's list.
    if let Some(bg_list) = srd.feat_list {
        let bg_list_id = bg_list.to_lowercase();
        let now_picks = table
            .seat(seat)
            .map(|c| c.draft.picks().clone())
            .unwrap_or_default();
        if now_picks.get("versatile").map(String::as_str) == Some("magic-initiate")
            && now_picks.get("versatile-spell-list").map(String::as_str)
                == Some(bg_list_id.as_str())
            && let Some(replacement) = build_groups(&now_picks)
                .into_iter()
                .find(|group| group.id == "versatile-spell-list")
                .and_then(|group| {
                    group
                        .options
                        .into_iter()
                        .map(|option| option.id)
                        .find(|id| *id != bg_list_id)
                })
        {
            let moved = table.choose(seat, "versatile-spell-list", &replacement, &HeroRules)?;
            lines.push(transition_line(&moved, Some("versatile-spell-list")));
        }
    }
    // Reconcile Rogue Expertise if a chosen expertise skill belonged to the previous background.
    let now_picks = table
        .seat(seat)
        .map(|c| c.draft.picks().clone())
        .unwrap_or_default();
    if let Some(group) = build_groups(&now_picks)
        .into_iter()
        .find(|group| group.id == "expertise")
    {
        for slot in &group.slots {
            let current = table
                .seat(seat)
                .and_then(|c| c.draft.picks().get(slot).cloned());
            if let Some(chosen) = current
                && !group.options.iter().any(|opt| opt.id == chosen)
            {
                let latest = table
                    .seat(seat)
                    .map(|c| c.draft.picks().clone())
                    .unwrap_or_default();
                let used: Vec<&str> = group
                    .slots
                    .iter()
                    .filter(|other| *other != slot)
                    .filter_map(|other| latest.get(other).map(String::as_str))
                    .collect();
                if let Some(replacement) = group
                    .options
                    .iter()
                    .map(|opt| opt.id.clone())
                    .find(|id| !used.contains(&id.as_str()))
                {
                    let moved = table.choose(seat, slot, &replacement, &HeroRules)?;
                    lines.push(transition_line(&moved, Some(slot)));
                }
            }
        }
    }
    Ok(())
}

/// Applies a `BuildChoose` step to `table` for `seat`, reconciling owner-slot transitions
/// (background switch, standard-array switch, background ability increase mode) and permitting
/// transient over-budget Point Buy drafting so every button stays responsive across state changes.
pub(in crate::creation) fn apply_choose(
    table: &mut CreationTable,
    seat: SeatId,
    choose: &BuildChoose,
    lines: &mut Vec<String>,
) -> Result<(), CreationError> {
    let mut switched_to_standard_array = false;
    let mut switched_background = false;
    let mut switched_to_two_and_one = false;
    for pick in &choose.picks {
        let moved = table.choose(seat, &pick.slot, &pick.option, &HeroRules)?;
        lines.push(transition_line(&moved, Some(&pick.slot)));
        if pick.slot == "ability-method" && pick.option == "standard-array" {
            switched_to_standard_array = true;
        }
        if pick.slot == "background" {
            switched_background = true;
        }
        if pick.slot == "ability-increase" && pick.option == "two-and-one" {
            switched_to_two_and_one = true;
        }
    }
    for slot in &choose.clear {
        lines.push(transition_line(
            &table.clear(seat, slot, &HeroRules)?,
            Some(slot),
        ));
    }
    if switched_to_standard_array {
        reconcile_standard_array(table, seat, lines)?;
    }
    if switched_background {
        reconcile_after_background_change(table, seat, lines)?;
    } else if switched_to_two_and_one {
        reconcile_background_increases(table, seat, lines)?;
    }
    if !choose.picks.is_empty() || !choose.clear.is_empty() {
        match table.fill(seat, &HeroRules, &mut picker()) {
            Ok(moved) => lines.push(transition_line(&moved, None)),
            Err(CreationError::PickRefused {
                slot: Some(ref slot),
                ..
            }) if slot == "ability-method" && is_point_buy_over_budget(table.seat(seat)) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
