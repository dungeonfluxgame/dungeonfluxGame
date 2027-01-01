//! Strict parser and sanitizer for Storyteller turn JSON responses and damage dice strings.

use crate::narrative::story_spine::{
    MAXIMUM_TIME_ADVANCE_MINUTES, MAXIMUM_WEATHER_CHARS, normalize_obstacle_key, truncate_chars,
};
use crate::narrative::turn_loop::clues::{MAXIMUM_NPC_KNOWS, lead_stable_id};
use crate::narrative::turn_loop::speech_timing::truncate_condition;
use crate::speech::Speech;
use df_playground::limits::MAXIMUM_SUGGESTED_CHOICES;
use df_providers::{has_v3_audio_tags, strip_v3_audio_tags};
use df_rules::roll::DiceExpression;
use serde_json::Value;
use std::str::FromStr;

use super::types::{
    MAXIMUM_ROLL_DC, MINIMUM_ROLL_DC, SpeakerKind, StorytellerTurn, TurnParseError, TurnRollKind,
    VisualConditionTarget,
};

/// Validates a model JSON candidate against [`StorytellerTurn`] and the active seated `seat_ids`.
pub(in crate::narrative) fn parse_turn_response(
    value: &Value,
    active_seats: &[u64],
) -> Result<StorytellerTurn, TurnParseError> {
    let mut parsed: StorytellerTurn = serde_json::from_value(value.clone())
        .map_err(|error| TurnParseError::MalformedJson(error.to_string()))?;
    parsed.narration_performance = parsed
        .narration_performance
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    let raw_narration = parsed.narration.trim();
    if parsed.narration_performance.is_none() && has_v3_audio_tags(raw_narration) {
        parsed.narration_performance = Some(raw_narration.to_owned());
    }
    let clean_narration = strip_v3_audio_tags(raw_narration);
    parsed.narration = if clean_narration.is_empty() {
        parsed
            .narration_performance
            .as_deref()
            .map(strip_v3_audio_tags)
            .unwrap_or_default()
    } else {
        clean_narration
    };
    parsed.speaker = parsed.speaker.trim().to_owned();
    parsed.location = parsed.location.trim().to_owned();
    parsed.prompt_for_party = parsed.prompt_for_party.trim().to_owned();
    parsed.scene_visual_prompt = parsed.scene_visual_prompt.trim().to_owned();
    if let Some(npc) = &mut parsed.npc_speech {
        npc.speaker = npc.speaker.trim().to_owned();
        npc.spoken_performance = npc
            .spoken_performance
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        let raw_line = npc.line.trim();
        if npc.spoken_performance.is_none() && has_v3_audio_tags(raw_line) {
            npc.spoken_performance = Some(raw_line.to_owned());
        }
        let clean_line = strip_v3_audio_tags(raw_line);
        npc.line = if clean_line.is_empty() {
            npc.spoken_performance
                .as_deref()
                .map(strip_v3_audio_tags)
                .unwrap_or_default()
        } else {
            clean_line
        };
        npc.npc_knows = npc
            .npc_knows
            .iter()
            .map(|fact| fact.trim())
            .filter(|fact| !fact.is_empty())
            .take(MAXIMUM_NPC_KNOWS)
            .map(str::to_owned)
            .collect();
        npc.addressed_npc = npc
            .addressed_npc
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        if npc.speaker.is_empty() {
            return Err(TurnParseError::EmptyField("npc_speech.speaker"));
        }
        if npc.line.is_empty() {
            return Err(TurnParseError::EmptyField("npc_speech.line"));
        }
    }
    let direct_npc_reply = parsed.speaker_kind == SpeakerKind::Npc && parsed.npc_speech.is_some();
    if parsed.narration.is_empty() && !direct_npc_reply {
        return Err(TurnParseError::EmptyField("narration"));
    }
    if parsed.speaker.is_empty() {
        return Err(TurnParseError::EmptyField("speaker"));
    }
    if parsed.location.is_empty() {
        return Err(TurnParseError::EmptyField("location"));
    }
    if parsed.prompt_for_party.is_empty() {
        return Err(TurnParseError::EmptyField("prompt_for_party"));
    }
    parsed.suggested_actions = parsed
        .suggested_actions
        .into_iter()
        .filter_map(|mut card| {
            card.label = card.label.trim().to_owned();
            card.line = card.line.trim().to_owned();
            (!card.label.is_empty() && !card.line.is_empty()).then_some(card)
        })
        .take(MAXIMUM_SUGGESTED_CHOICES)
        .collect();
    parsed.story_lead_update = parsed
        .story_lead_update
        .as_deref()
        .map(str::trim)
        .filter(|lead| !lead.is_empty())
        .map(str::to_owned);
    parsed.lead_update = parsed.lead_update.and_then(|mut update| {
        update.lead_key = normalize_obstacle_key(&update.lead_key).unwrap_or_default();
        update.title = crate::seat::live_state::truncate_clue_text(
            update.title.trim(),
            crate::seat::live_state::MAXIMUM_CLUE_TITLE_CHARS,
        );
        update.summary = crate::seat::live_state::truncate_clue_text(
            update.summary.trim(),
            crate::seat::live_state::MAXIMUM_CLUE_DETAIL_CHARS,
        );
        if update.title.is_empty() && update.summary.is_empty() {
            return None;
        }
        if update.lead_key.is_empty() {
            update.lead_key = normalize_obstacle_key(&update.title)
                .unwrap_or_else(|| lead_stable_id(&update.summary));
        }
        Some(update)
    });
    parsed.time_advance_minutes = parsed
        .time_advance_minutes
        .min(MAXIMUM_TIME_ADVANCE_MINUTES);
    parsed.weather_update = parsed
        .weather_update
        .as_deref()
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(|w| truncate_chars(w, MAXIMUM_WEATHER_CHARS));
    parsed.active_obstacle_key = parsed
        .active_obstacle_key
        .as_deref()
        .and_then(normalize_obstacle_key);
    parsed.seat_asks = parsed
        .seat_asks
        .into_iter()
        .filter_map(|mut draft| {
            if !active_seats.contains(&draft.seat) {
                return None;
            }
            draft.prompt = draft.prompt.trim().to_owned();
            draft.suggested_actions = draft
                .suggested_actions
                .into_iter()
                .filter_map(|mut card| {
                    card.label = card.label.trim().to_owned();
                    card.line = card.line.trim().to_owned();
                    (!card.label.is_empty() && !card.line.is_empty()).then_some(card)
                })
                .take(MAXIMUM_SUGGESTED_CHOICES)
                .collect();
            (!draft.prompt.is_empty() || !draft.suggested_actions.is_empty()).then_some(draft)
        })
        .collect();
    for npc in &mut parsed.scene_npcs {
        npc.name = npc.name.trim().to_owned();
        npc.look = npc.look.trim().to_owned();
        if npc.name.is_empty() {
            return Err(TurnParseError::EmptyField("scene_npcs.name"));
        }
        let name_slug = Speech::npc_voice_slug(&npc.name);
        npc.replaces_name = npc
            .replaces_name
            .as_deref()
            .map(str::trim)
            .filter(|old| {
                !old.is_empty()
                    && !old.eq_ignore_ascii_case(&npc.name)
                    && name_slug.as_deref().is_none_or(|slug| {
                        Speech::npc_voice_slug(old)
                            .as_deref()
                            .is_none_or(|old_slug| !old_slug.eq_ignore_ascii_case(slug))
                    })
            })
            .map(str::to_owned);
        npc.visual_condition = npc
            .visual_condition
            .as_deref()
            .map(str::trim)
            .filter(|cond| !cond.is_empty())
            .map(truncate_condition);
    }
    parsed.visual_condition_updates = parsed
        .visual_condition_updates
        .into_iter()
        .filter_map(|mut update| {
            update.name = update.name.trim().to_owned();
            update.condition = update
                .condition
                .as_deref()
                .map(str::trim)
                .filter(|cond| !cond.is_empty())
                .map(truncate_condition);
            let has_target = !update.name.is_empty()
                || (update.target_type == VisualConditionTarget::Hero && update.seat.is_some());
            has_target.then_some(update)
        })
        .collect();
    if !parsed.render_scene_plate {
        parsed.scene_visual_prompt.clear();
    }
    if let Some(roll) = &mut parsed.roll_request {
        roll.label = roll.label.trim().to_owned();
        roll.dc_or_ac = roll.dc_or_ac.clamp(MINIMUM_ROLL_DC, MAXIMUM_ROLL_DC);
        roll.target_name = roll
            .target_name
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        roll.weapon_name = roll
            .weapon_name
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        roll.damage_dice = roll
            .damage_dice
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        if roll.label.is_empty() {
            return Err(TurnParseError::EmptyField("roll_request.label"));
        }
        if !active_seats.contains(&roll.seat) {
            return Err(TurnParseError::InvalidRollSeat { seat: roll.seat });
        }
        if roll.kind == TurnRollKind::SkillCheck && roll.skill.is_none() {
            return Err(TurnParseError::MissingSkillForSkillCheck);
        }
        // Validate damage_dice without stripping valid flat integers ("1", "2") or "1d1" syntax,
        // and never print via raw `eprintln!` (invalid strings are logged cleanly via
        // `app.record_line` when the roll executes).
        if let Some(dice) = roll.damage_dice.as_deref() {
            let trimmed = dice.trim();
            if parse_damage_dice_expression(trimmed).is_some() {
                roll.damage_dice = Some(trimmed.to_owned());
            }
        }
    }
    if let Some(trigger) = &mut parsed.combat_trigger {
        trigger.title = trigger.title.trim().to_owned();
        if trigger.title.is_empty() {
            return Err(TurnParseError::EmptyField("combat_trigger.title"));
        }
    }
    Ok(parsed)
}

/// Parses a model-supplied damage dice string into a [`DiceExpression`], accepting standard
/// `NdS[+/-M]` dice, flat positive integers (`"1"`, `"3"`), and `"Nd1[+/-M]"` flat-damage syntax
/// (mapped to `count = 0, die = DieSize::D4, modifier = flat` matching `sheet::unarmed_strike`).
pub(in crate::narrative::turn_loop) fn parse_damage_dice_expression(
    raw: &str,
) -> Option<DiceExpression> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(expr) = DiceExpression::from_str(trimmed) {
        return Some(expr);
    }
    if let Ok(flat) = trimmed.parse::<i16>()
        && flat > 0
    {
        return Some(DiceExpression {
            count: 0,
            die: df_rules::roll::DieSize::D4,
            modifier: flat,
        });
    }
    if let Some((count_str, rest)) = trimmed.split_once(['d', 'D']) {
        let count: i16 = if count_str.is_empty() {
            1
        } else {
            count_str.parse::<i16>().ok()?
        };
        if count <= 0 {
            return None;
        }
        let (sides_str, bonus) = match rest.find(['+', '-']) {
            Some(split) => {
                let (s, m) = rest.split_at(split);
                let parsed_mod = m.parse::<i16>().ok()?;
                (s, parsed_mod)
            }
            None => (rest, 0),
        };
        if sides_str == "1" {
            let total = count.saturating_add(bonus).max(1);
            return Some(DiceExpression {
                count: 0,
                die: df_rules::roll::DieSize::D4,
                modifier: total,
            });
        }
    }
    None
}
