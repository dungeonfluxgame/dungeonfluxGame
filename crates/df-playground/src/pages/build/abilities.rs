//! Ability Scores Studio: Point Buy budget / Standard Array pool bar, background bonus mode
//! controls, and the unified 6-ability allotment matrix (`pages::build`).

use std::cmp::Ordering;

use super::super::creation::{BuildGroup, CreationView};
use super::blocks::{AbilityBarMode, AbilityBonusControls, AbilityRow, CreatorBlock, CreatorChip};
use super::model::{
    ABILITY_INCREASE, ABILITY_METHOD, ABILITY_SCORES, BuildPart, BuildTap, BuildUi, INCREASE_ONE,
    INCREASE_TWO, INCREASES, ONE_EACH, POINT_BUY, STANDARD_ARRAY, TWO_AND_ONE,
};
use super::shared::{
    find_sheet_ability, group, is_key_ability, part_dock_buttons, pick_tap, selected_option,
    short_ability, signed, titled,
};
use crate::phone_kit::page::{Block, Mark};
use crate::phone_kit::shell::{ButtonSpec, PillTone};

/// Ability Scores Studio: single-line method switch, sticky Point Buy budget / Standard Array
/// pool bar, single-line Background bonus mode switch, and a compact 6-row ability matrix showing
/// host-derived `Base · +Bonus → Final (Mod)`, key ability badges, steppers, and inline +2/+1.
pub(super) fn abilities_blocks(
    view: &CreationView,
    ui: &BuildUi,
    blocks: &mut Vec<Block>,
) -> Vec<ButtonSpec> {
    if let Some(method_group) = group(view, ABILITY_METHOD) {
        blocks.push(Block::Creator(CreatorBlock::SegmentBar {
            label: None,
            options: segment_options(view, method_group),
        }));
    }

    let method = view.picks.get(ABILITY_METHOD).map(String::as_str);
    let is_point_buy = method == Some(POINT_BUY);
    let is_standard_array = method == Some(STANDARD_ARRAY);

    let Some(scores_group) = group(view, ABILITY_SCORES) else {
        return part_dock_buttons(view, ui, BuildPart::Abilities);
    };

    let focused_slot = ui
        .focused_ability
        .as_deref()
        .filter(|slot| scores_group.slots.iter().any(|s| s == slot))
        .or_else(|| {
            view.key_abilities
                .first()
                .map(String::as_str)
                .filter(|slot| scores_group.slots.iter().any(|s| s == slot))
        })
        .or_else(|| scores_group.slots.first().map(String::as_str))
        .unwrap_or("strength");

    if is_point_buy {
        if let Some(pb) = &view.point_buy {
            let percent = if pb.budget == 0 {
                0
            } else {
                let raw = (u32::from(pb.spent) * 100) / u32::from(pb.budget);
                u8::try_from(raw.min(100)).unwrap_or(100)
            };
            let status = match pb.remaining.cmp(&0) {
                Ordering::Greater => Mark {
                    text: format!("{} / {} left", pb.remaining, pb.budget),
                    tone: PillTone::Accent,
                },
                Ordering::Equal => Mark {
                    text: "All spent · Ready".to_owned(),
                    tone: PillTone::Good,
                },
                Ordering::Less => Mark {
                    text: format!("{} over budget", -pb.remaining),
                    tone: PillTone::Warn,
                },
            };
            blocks.push(Block::Creator(CreatorBlock::AbilityBar {
                mode: AbilityBarMode::PointBuy {
                    spent: pb.spent,
                    budget: pb.budget,
                    remaining: pb.remaining,
                    percent,
                    status,
                },
                swap_note: None,
            }));
        }
    } else if is_standard_array {
        let pool = scores_group
            .options
            .iter()
            .map(|option| {
                let holder = scores_group
                    .slots
                    .iter()
                    .find(|slot| view.picks.get(*slot) == Some(&option.id));
                let active = holder.is_some_and(|slot| slot == focused_slot);
                let action = standard_array_swap_tap(view, scores_group, focused_slot, &option.id)
                    .map(|tap| tap.action());
                CreatorChip {
                    label: option.label.clone(),
                    sub: holder.map(|slot| short_ability(slot).to_owned()),
                    active,
                    action,
                }
            })
            .collect();
        blocks.push(Block::Creator(CreatorBlock::AbilityBar {
            mode: AbilityBarMode::StandardArray {
                focused_label: titled(focused_slot),
                pool,
            },
            swap_note: ui.swap_note.clone(),
        }));
    }

    if let Some(inc_mode_group) = group(view, ABILITY_INCREASE) {
        let bg_name = selected_option(view, "background")
            .map(|opt| opt.label.as_str())
            .unwrap_or("Background");
        blocks.push(Block::Creator(CreatorBlock::SegmentBar {
            label: Some(format!("{bg_name} bonuses")),
            options: segment_options(view, inc_mode_group),
        }));
    }

    let inc_mode = view.picks.get(ABILITY_INCREASE).map(String::as_str);
    let eligible_increases = eligible_background_abilities(view);
    let ctx = AbilityRowContext {
        view,
        scores_group,
        is_point_buy,
        is_standard_array,
        inc_mode,
        eligible: &eligible_increases,
    };

    let rows = scores_group
        .slots
        .iter()
        .map(|slot| build_ability_row(&ctx, slot, focused_slot == slot))
        .collect();
    blocks.push(Block::Creator(CreatorBlock::AbilityMatrix { rows }));

    part_dock_buttons(view, ui, BuildPart::Abilities)
}

fn segment_options(view: &CreationView, group: &BuildGroup) -> Vec<CreatorChip> {
    group
        .options
        .iter()
        .map(|option| {
            let (tap, chosen) = pick_tap(view, group, &option.id);
            CreatorChip {
                label: option.label.clone(),
                sub: None,
                active: chosen,
                action: tap.map(|tap| tap.action()),
            }
        })
        .collect()
}

fn eligible_background_abilities(view: &CreationView) -> Vec<String> {
    if let Some(inc_group) = group(view, INCREASES) {
        return inc_group.options.iter().map(|opt| opt.id.clone()).collect();
    }
    let Some(bg) = selected_option(view, "background") else {
        return Vec::new();
    };
    let Some(impact) = &bg.impact else {
        return Vec::new();
    };
    for line in impact.lines() {
        if let Some(rest) = line.strip_prefix("Abilities: ") {
            return rest
                .split(',')
                .map(|item| item.trim().to_ascii_lowercase())
                .filter(|item| !item.is_empty())
                .collect();
        }
    }
    Vec::new()
}

fn background_bonus_for(
    view: &CreationView,
    slot: &str,
    inc_mode: Option<&str>,
    eligible: &[String],
) -> u8 {
    let is_eligible = eligible.iter().any(|item| item.eq_ignore_ascii_case(slot));
    if !is_eligible {
        return 0;
    }
    if inc_mode == Some(ONE_EACH) {
        return 1;
    }
    let mut bonus = 0_u8;
    if view
        .picks
        .get(INCREASE_TWO)
        .is_some_and(|val| val.eq_ignore_ascii_case(slot))
    {
        bonus = bonus.saturating_add(2);
    }
    if view
        .picks
        .get(INCREASE_ONE)
        .is_some_and(|val| val.eq_ignore_ascii_case(slot))
    {
        bonus = bonus.saturating_add(1);
    }
    bonus
}

fn bonus_toggle_tap(
    target_slot: &str,
    other_slot: &str,
    target_active: bool,
    other_active: bool,
    current_target: Option<&str>,
    slot: &str,
) -> BuildTap {
    if target_active {
        BuildTap::Pick {
            set: Vec::new(),
            clear: vec![target_slot.to_owned()],
        }
    } else if other_active {
        // Explicit swap: move target bonus here and shift previous holder into the other bonus (or clear it).
        let mut set = vec![(target_slot.to_owned(), slot.to_owned())];
        let mut clear = Vec::new();
        if let Some(prev_target) = current_target {
            set.push((other_slot.to_owned(), prev_target.to_owned()));
        } else {
            clear.push(other_slot.to_owned());
        }
        BuildTap::Pick { set, clear }
    } else {
        BuildTap::Pick {
            set: vec![(target_slot.to_owned(), slot.to_owned())],
            clear: Vec::new(),
        }
    }
}

fn bonus_controls_for(
    view: &CreationView,
    slot: &str,
    inc_mode: Option<&str>,
    eligible: &[String],
) -> Option<AbilityBonusControls> {
    if !eligible.iter().any(|item| item.eq_ignore_ascii_case(slot)) {
        return None;
    }
    if inc_mode == Some(ONE_EACH) {
        return Some(AbilityBonusControls {
            two_active: false,
            two_action: None,
            one_active: false,
            one_action: None,
            static_one: true,
        });
    }
    if inc_mode != Some(TWO_AND_ONE) {
        return None;
    }
    let current_two = view.picks.get(INCREASE_TWO).map(String::as_str);
    let current_one = view.picks.get(INCREASE_ONE).map(String::as_str);
    let two_active = current_two == Some(slot);
    let one_active = current_one == Some(slot);

    let two_tap = bonus_toggle_tap(
        INCREASE_TWO,
        INCREASE_ONE,
        two_active,
        one_active,
        current_two,
        slot,
    );
    let one_tap = bonus_toggle_tap(
        INCREASE_ONE,
        INCREASE_TWO,
        one_active,
        two_active,
        current_one,
        slot,
    );

    Some(AbilityBonusControls {
        two_active,
        two_action: Some(two_tap.action()),
        one_active,
        one_action: Some(one_tap.action()),
        static_one: false,
    })
}

fn standard_array_swap_tap(
    view: &CreationView,
    group: &BuildGroup,
    slot: &str,
    target_value: &str,
) -> Option<BuildTap> {
    let current = view.picks.get(slot);
    if current.map(String::as_str) == Some(target_value) {
        return None;
    }
    let mut set = vec![(slot.to_owned(), target_value.to_owned())];
    let mut clear = Vec::new();
    if let Some(other) = group.slots.iter().find(|other| {
        other.as_str() != slot && view.picks.get(*other).map(String::as_str) == Some(target_value)
    }) {
        if let Some(mine) = current {
            set.push((other.clone(), mine.clone()));
        } else if let Some(unused) = group.options.iter().find(|candidate| {
            candidate.id != target_value
                && !group
                    .slots
                    .iter()
                    .any(|s| view.picks.get(s) == Some(&candidate.id))
        }) {
            set.push((other.clone(), unused.id.clone()));
        } else {
            clear.push(other.clone());
        }
    }
    Some(BuildTap::Pick { set, clear })
}

struct AbilityRowContext<'a> {
    view: &'a CreationView,
    scores_group: &'a BuildGroup,
    is_point_buy: bool,
    is_standard_array: bool,
    inc_mode: Option<&'a str>,
    eligible: &'a [String],
}

fn build_ability_row(ctx: &AbilityRowContext<'_>, slot: &str, focused: bool) -> AbilityRow {
    let view = ctx.view;
    let scores_group = ctx.scores_group;
    let is_point_buy = ctx.is_point_buy;
    let is_standard_array = ctx.is_standard_array;
    let inc_mode = ctx.inc_mode;
    let eligible = ctx.eligible;
    let base_raw = view.picks.get(slot).map(String::as_str).unwrap_or("—");
    let base_num = base_raw.parse::<u8>().ok();
    let bonus_val = background_bonus_for(view, slot, inc_mode, eligible);
    let sheet_ab = view
        .sheet
        .as_ref()
        .and_then(|sheet| find_sheet_ability(sheet, slot));

    let formula = match (sheet_ab, bonus_val) {
        (Some(ability), bonus) if bonus > 0 => format!(
            "{base_raw} · +{bonus} → {} ({})",
            ability.score,
            signed(i64::from(ability.modifier))
        ),
        (Some(ability), _) => format!(
            "{base_raw} → {} ({})",
            ability.score,
            signed(i64::from(ability.modifier))
        ),
        (None, bonus) if bonus > 0 => format!("{base_raw} · +{bonus}"),
        (None, _) => format!("Base {base_raw}"),
    };

    let (dec_action, dec_cost, inc_action, inc_cost) = if is_point_buy {
        point_buy_steppers(view, scores_group, slot, base_num)
    } else if is_standard_array {
        standard_array_steppers(view, scores_group, slot, base_raw)
    } else {
        (None, None, None, None)
    };

    AbilityRow {
        slot: slot.to_owned(),
        short: short_ability(slot).to_owned(),
        name: titled(slot),
        key_for_class: is_key_ability(view, slot),
        focused: is_standard_array && focused,
        focus_action: is_standard_array.then(|| BuildTap::SelectAbility(slot.to_owned()).action()),
        formula,
        base_score: base_raw.to_owned(),
        dec_action,
        dec_cost,
        inc_action,
        inc_cost,
        bonus: bonus_controls_for(view, slot, inc_mode, eligible),
    }
}

fn point_buy_steppers(
    view: &CreationView,
    scores_group: &BuildGroup,
    slot: &str,
    base_num: Option<u8>,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let Some(current) = base_num else {
        return (None, None, None, None);
    };
    let mut allowed: Vec<u8> = scores_group
        .options
        .iter()
        .filter_map(|opt| opt.id.parse::<u8>().ok())
        .collect();
    allowed.sort_unstable();
    let Some(pos) = allowed.iter().position(|val| *val == current) else {
        return (None, None, None, None);
    };

    let cost_of = |score: u8| -> Option<i16> {
        view.point_buy.as_ref().and_then(|pb| {
            pb.costs
                .iter()
                .find_map(|(known, cost)| (*known == score).then_some(i16::from(*cost)))
        })
    };
    let remaining = view.point_buy.as_ref().map(|pb| pb.remaining);

    let (dec_action, dec_cost) = if pos > 0 {
        let lower = allowed[pos - 1];
        let refund = match (cost_of(current), cost_of(lower)) {
            (Some(now), Some(prev)) if now > prev => Some(format!("+{}pt", now - prev)),
            _ => None,
        };
        let tap = BuildTap::Pick {
            set: vec![(slot.to_owned(), lower.to_string())],
            clear: Vec::new(),
        };
        (Some(tap.action()), refund)
    } else {
        (None, None)
    };

    let (inc_action, inc_cost) = if pos + 1 < allowed.len() {
        let higher = allowed[pos + 1];
        let step_cost = match (cost_of(higher), cost_of(current)) {
            (Some(next), Some(now)) => Some(next - now),
            _ => None,
        };
        let affordable = match (step_cost, remaining) {
            (Some(cost), Some(left)) => cost <= left,
            _ => true,
        };
        let cost_label = step_cost.map(|cost| format!("{cost}pt"));
        let action = affordable.then(|| {
            BuildTap::Pick {
                set: vec![(slot.to_owned(), higher.to_string())],
                clear: Vec::new(),
            }
            .action()
        });
        (action, cost_label)
    } else {
        (None, None)
    };

    (dec_action, dec_cost, inc_action, inc_cost)
}

fn standard_array_steppers(
    view: &CreationView,
    scores_group: &BuildGroup,
    slot: &str,
    base_raw: &str,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let mut sorted: Vec<u8> = scores_group
        .options
        .iter()
        .filter_map(|opt| opt.id.parse::<u8>().ok())
        .collect();
    sorted.sort_unstable();
    let Some(current) = base_raw.parse::<u8>().ok() else {
        return (None, None, None, None);
    };
    let Some(pos) = sorted.iter().position(|val| *val == current) else {
        return (None, None, None, None);
    };
    let dec = (pos > 0)
        .then(|| {
            standard_array_swap_tap(view, scores_group, slot, &sorted[pos - 1].to_string())
                .map(|tap| tap.action())
        })
        .flatten();
    let inc = (pos + 1 < sorted.len())
        .then(|| {
            standard_array_swap_tap(view, scores_group, slot, &sorted[pos + 1].to_string())
                .map(|tap| tap.action())
        })
        .flatten();
    (dec, None, inc, None)
}
