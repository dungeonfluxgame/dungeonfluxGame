//! Mechanical roll resolution, narrative magic/inventory execution, and autonomous combat launch
//! with tabletop melee fallback (`ALPHA-042`, `ALPHA-046`, `ALPHA-090`, `ALPHA-158`, `V-STATE01`).

use crate::creation::{NarrativeMagicAction, execute_narrative_magic_action};
use crate::persona::check::CheckRoutes;
use crate::state::AppState;
use df_rules::roll::Ability;
use std::sync::Arc;

use super::DmLoopState;
use super::facts::PartyHeroSnapshot;
use super::inventory_spells::{apply_narrative_inventory_changes, record_active_timed_spell};
use super::schema::{NpcSpeech, StorytellerTurn, TurnRollKind, parse_damage_dice_expression};

/// Maximum recent mechanical roll summaries kept in turn context so checks never loop.
const MAXIMUM_RECENT_ROLLS: usize = 8;

pub(super) struct TurnMechanicsOutcome {
    pub(super) resolved_roll: Option<(String, &'static str, bool)>,
    pub(super) magic_applied_summary: Option<String>,
}

pub(super) struct CombatLaunchContext<'a> {
    pub(super) turn: &'a StorytellerTurn,
    pub(super) action_seat: u64,
    pub(super) action_target: Option<&'a str>,
    pub(super) primary_addressed_npc: Option<&'a str>,
    pub(super) effective_npc_speech: Option<&'a NpcSpeech>,
}

pub(super) fn record_recent_roll(recent_rolls: &mut Vec<String>, summary: String) {
    recent_rolls.push(summary);
    if recent_rolls.len() > MAXIMUM_RECENT_ROLLS {
        let excess = recent_rolls.len() - MAXIMUM_RECENT_ROLLS;
        recent_rolls.drain(..excess);
    }
}

/// Authoritative tabletop SRD melee/unarmed attack fallback when the 3D `df-battle` server is
/// unreachable, ensuring declared physical violence ALWAYS produces a real mechanical outcome.
pub(super) async fn resolve_battle_launch_fallback_roll(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    action_seat: u64,
    trigger_title: &str,
    target_name: Option<&str>,
) -> Option<(String, &'static str, bool)> {
    const TABLETOP_BRAWL_FALLBACK_AC: u8 = 10;
    let label = if trigger_title.trim().is_empty() {
        "Tabletop Melee Strike".to_owned()
    } else {
        format!("Tabletop Brawl — {}", trigger_title.trim())
    };
    // Pass `damage_dice: None` with `weapon_name: Some("Unarmed Strike")` so
    // `CheckRoutes::resolve_narrative_roll` derives damage from the acting hero's authoritative
    // sheet Unarmed Strike (`1 + str_mod`, minimum 1, matching `sheet::unarmed_strike`).
    match CheckRoutes::resolve_narrative_roll(
        app,
        action_seat,
        TurnRollKind::AttackRoll.key(),
        Ability::Strength,
        None,
        TABLETOP_BRAWL_FALLBACK_AC,
        &label,
        target_name,
        Some("Unarmed Strike"),
        None,
    )
    .await
    {
        Ok((view, damage_view, critical, summary)) => {
            let d20 = view
                .dice
                .iter()
                .find(|die| die.kept)
                .map_or(0, |die| die.face);
            let modifier: i32 = view.modifiers.iter().map(|entry| entry.value).sum();
            let dmg_total = damage_view.as_ref().map_or(0, |dmg| dmg.total);
            let outcome_key = view.outcome.map_or("rolled", |o| o.key());
            app.record_line_and_echo(format!(
                "NARRATIVE battle_fallback_roll_resolved seat={action_seat} kind=attack_roll \
                 d20={d20} mod={modifier} total={} target={TABLETOP_BRAWL_FALLBACK_AC} \
                 outcome={outcome_key} damage={dmg_total} crit={critical}",
                view.total,
            ));
            let decisive_breakthrough =
                d20 == 20 || view.total >= i32::from(TABLETOP_BRAWL_FALLBACK_AC).saturating_add(5);
            record_recent_roll(&mut state.recent_rolls, summary.clone());
            app.seats().talk().hear(None, &summary);
            Some((summary, outcome_key, decisive_breakthrough))
        }
        Err(error) => {
            app.record_line_and_echo(format!(
                "NARRATIVE battle_fallback_roll_failed seat={action_seat} error={}",
                error.key()
            ));
            None
        }
    }
}

/// Mechanically resolves any requested SRD 5.2.1 check/saving throw/attack roll (`ALPHA-042`,
/// `ALPHA-046`), narrative spell/healing/damage/rest action (`ALPHA-158`), and authoritative
/// `WorldBook` Bag coin/item exchanges (`V-STATE01`).
pub(super) async fn resolve_turn_mechanics(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    turn: &StorytellerTurn,
    party: &[PartyHeroSnapshot],
    actor_name: &str,
    world_clock_minutes: u64,
) -> TurnMechanicsOutcome {
    // 1. Mechanically resolve any requested SRD 5.2.1 check, saving throw, or attack roll
    //    (ALPHA-042, ALPHA-046).
    let resolved_roll = if let Some(roll) = &turn.roll_request {
        let is_unarmed = roll
            .weapon_name
            .as_deref()
            .is_some_and(|w| w.trim().eq_ignore_ascii_case("Unarmed Strike"));
        let damage_expr = roll.damage_dice.as_deref().and_then(|raw| {
            let trimmed = raw.trim();
            // For Unarmed Strike with flat "1" or "1d1", delegate to the hero's authoritative
            // sheet Unarmed Strike (`1 + str_mod`, minimum 1) in `resolve_narrative_roll`.
            if is_unarmed && (trimmed == "1" || trimmed.eq_ignore_ascii_case("1d1")) {
                return None;
            }
            let parsed = parse_damage_dice_expression(trimmed);
            if parsed.is_none() {
                app.record_line(format!(
                    "NARRATIVE invalid_damage_dice_cleared dice={trimmed:?}"
                ));
            }
            parsed
        });
        match CheckRoutes::resolve_narrative_roll(
            app,
            roll.seat,
            roll.kind.key(),
            roll.ability,
            roll.skill,
            roll.dc_or_ac,
            &roll.label,
            roll.target_name.as_deref(),
            roll.weapon_name.as_deref(),
            damage_expr,
        )
        .await
        {
            Ok((view, damage_view, critical, summary)) => {
                let d20 = view
                    .dice
                    .iter()
                    .find(|die| die.kept)
                    .map_or(0, |die| die.face);
                let modifier: i32 = view.modifiers.iter().map(|entry| entry.value).sum();
                let dmg_total = damage_view.as_ref().map_or(0, |dmg| dmg.total);
                let outcome_key = view.outcome.map_or("rolled", |o| o.key());
                app.record_line_and_echo(format!(
                    "NARRATIVE roll_resolved seat={} kind={} d20={d20} mod={modifier} total={} \
                     target={} outcome={outcome_key} damage={dmg_total} crit={critical}",
                    roll.seat,
                    roll.kind.key(),
                    view.total,
                    roll.dc_or_ac,
                ));
                let decisive_breakthrough =
                    d20 == 20 || view.total >= i32::from(roll.dc_or_ac).saturating_add(5);
                record_recent_roll(&mut state.recent_rolls, summary.clone());
                Some((summary, outcome_key, decisive_breakthrough))
            }
            Err(error) => {
                app.record_line_and_echo(format!(
                    "NARRATIVE roll_failed seat={} kind={} error={}",
                    roll.seat,
                    roll.kind.key(),
                    error.key()
                ));
                None
            }
        }
    } else {
        None
    };

    // 1b. Mechanically resolve any requested narrative spell, healing, damage, or rest action
    //     (`ALPHA-158`), updating live vitals/slots and recording the real outcome.
    let magic_applied_summary = if let Some(action) = &turn.magic_action {
        let outcome = execute_narrative_magic_action(app, action).await;
        record_recent_roll(&mut state.recent_rolls, outcome.summary.clone());
        if outcome.applied
            && let NarrativeMagicAction::CastSpell {
                caster_seat,
                spell_id,
                ..
            } = action
        {
            let caster_name = party
                .iter()
                .find(|hero| hero.seat == *caster_seat)
                .map(|hero| hero.name.as_str())
                .unwrap_or(actor_name);
            record_active_timed_spell(
                app,
                state,
                *caster_seat,
                caster_name,
                spell_id,
                world_clock_minutes,
            );
        }
        outcome.applied.then_some(outcome.summary)
    } else {
        None
    };

    // 1c. Synchronize any narrative coin spends/gains or physical item exchanges with each hero's
    //     authoritative `WorldBook` Bag (`V-STATE01`).
    apply_narrative_inventory_changes(app, party, &turn.inventory_changes).await;

    TurnMechanicsOutcome {
        resolved_roll,
        magic_applied_summary,
    }
}

/// Autonomous Storyteller combat trigger (`ALPHA-090`): when the closed-schema turn asks for
/// tactical combat and no battle is already active, launches the 3D battle engine and falls back
/// to an authoritative tabletop SRD melee roll on error so the session never wedges.
pub(super) async fn maybe_launch_turn_combat(
    app: &Arc<AppState>,
    state: &mut DmLoopState,
    resolved_roll: &mut Option<(String, &'static str, bool)>,
    ctx: CombatLaunchContext<'_>,
) -> bool {
    let mut battle_launched = app.battle_session().status().active;
    if let Some(trigger) = ctx.turn.combat_trigger.as_ref()
        && !battle_launched
    {
        let level = trigger.scene.level_id().to_owned();
        let preset = trigger.preset.key().to_owned();
        match crate::battle_session::launch_battle(
            app,
            crate::battle_session::LaunchBattleRequest {
                level: level.clone(),
                title: Some(trigger.title.clone()),
                encounter_id: Some(format!("narrative_turn_{}", state.turn_number)),
                battle_url: None,
                preset: Some(preset.clone()),
            },
        )
        .await
        {
            Ok(_) => {
                battle_launched = true;
                app.record_line_and_echo(format!(
                    "NARRATIVE battle_launched level={level} preset={preset}"
                ));
            }
            Err(err) => {
                app.record_line_and_echo(format!(
                    "NARRATIVE battle_launch_failed level={level} preset={preset} cause={err}"
                ));
                if resolved_roll.is_none() {
                    let fallback_target = ctx
                        .action_target
                        .or(ctx.primary_addressed_npc)
                        .or_else(|| ctx.effective_npc_speech.map(|npc| npc.speaker.as_str()))
                        .or_else(|| state.scene_npcs.first().map(|npc| npc.name.as_str()))
                        .map(str::to_owned);
                    *resolved_roll = resolve_battle_launch_fallback_roll(
                        app,
                        state,
                        ctx.action_seat,
                        &trigger.title,
                        fallback_target.as_deref(),
                    )
                    .await;
                }
            }
        }
    }
    battle_launched
}
