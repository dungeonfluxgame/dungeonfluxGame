//! Storyteller-requested narrative check, attack, damage, and healing roll resolution.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use df_playground::fixture::RollView;
use df_playground::limits::{
    MAXIMUM_ROLL_TUMBLE_MS, MINIMUM_ROLL_HOLD_MS, ROLL_CALL_MS, ROLL_EXIT_MS, ROLL_SETTLE_MS,
    ROLL_VERDICT_DELAY_MS,
};
use df_playground::scene::SceneChange;
use df_rules::roll::{
    Ability, AttackKind, D20Request, D20Test, DiceExpression, DiceRequest, DieRole, DieSize,
    ModifierLabel, Proficiency, RollMode, RollOutcome, RollRequest, RollStyle, Skill, Target,
    TargetLabel, apply_exhaustion_penalty,
};

use super::super::limits::RESULT_LEAD_MS;
use super::super::request::{AnswerField, CheckError, CheckRouteError, CheckSheet};
use super::super::routes::CheckRoutes;
use super::super::sheet::{UNARMED_STRIKE, read_sheet, unarmed_strike};
use super::super::view::roll_view;
use super::context::hydrate_live_context;
use super::pacer::{apply, damage_part, failed, next_roll_serial};
use crate::state::AppState;

impl CheckRoutes {
    /// Mechanically resolves a Storyteller-requested check, saving throw, or attack roll for
    /// `seat` using real CSPRNG dice through `df-rules`, the hero's derived sheet from
    /// `creation::sheet_file`, and displays the resulting `RollView` dice card on TV (`ALPHA-042`,
    /// `ALPHA-046`).
    ///
    /// On an `attack_roll` hit, also rolls weapon damage dice (doubling all damage dice on a
    /// critical hit per SRD 5.2.1 p. 16). Returns `(roll_view, damage_view, critical, summary)`.
    #[allow(clippy::too_many_arguments, reason = "typed narrative roll fields")]
    pub(crate) async fn resolve_narrative_roll(
        app: &Arc<AppState>,
        seat: u64,
        kind_key: &str,
        ability: Ability,
        skill: Option<Skill>,
        dc_or_ac: u8,
        label: &str,
        target_name: Option<&str>,
        weapon_name: Option<&str>,
        damage_dice: Option<DiceExpression>,
    ) -> Result<(RollView, Option<RollView>, bool, String), CheckRouteError> {
        let sheet = load_seat_or_baseline_sheet(app, seat).await;
        let (live_ctx, _) = hydrate_live_context(app, &sheet.id).await;
        let exhaustion = live_ctx.as_ref().map_or(0, |ctx| ctx.exhaustion);

        let matched_attack = if kind_key == "attack_roll" {
            weapon_name
                .and_then(|wanted| {
                    let clean = wanted.trim();
                    sheet.attacks.iter().find(|attack| {
                        attack.id.eq_ignore_ascii_case(clean)
                            || attack.name.eq_ignore_ascii_case(clean)
                    })
                })
                .or_else(|| {
                    sheet
                        .attacks
                        .iter()
                        .find(|attack| attack.id != UNARMED_STRIKE)
                })
                .or_else(|| sheet.attacks.first())
        } else {
            None
        };

        let (d20_request, attack_ability, attack_style) = match kind_key {
            "skill_check" => {
                let chosen = skill.ok_or_else(|| {
                    failed(CheckError::MissingField {
                        field: AnswerField::Skill,
                    })
                })?;
                let eff_ability = chosen.ability();
                let base_mod = sheet.modifier(eff_ability).unwrap_or(0);
                let proficiency = if sheet.skill_expertise.contains(&chosen) {
                    Proficiency::Expertise {
                        bonus: sheet.proficiency_bonus,
                    }
                } else if sheet.skill_proficiencies.contains(&chosen) {
                    Proficiency::Proficient {
                        bonus: sheet.proficiency_bonus,
                    }
                } else {
                    Proficiency::None
                };
                let ability_modifier = match sheet.skill_totals.get(&chosen) {
                    Some(&total) => {
                        let held = match proficiency {
                            Proficiency::Expertise { bonus } => i16::from(bonus) * 2,
                            Proficiency::Proficient { bonus } => i16::from(bonus),
                            _ => 0,
                        };
                        let rest = i16::from(total) - i16::from(base_mod) - held;
                        base_mod.saturating_add(i8::try_from(rest).unwrap_or(if rest < 0 {
                            i8::MIN
                        } else {
                            i8::MAX
                        }))
                    }
                    None => base_mod,
                };
                (
                    RollRequest::D20(D20Request {
                        test: D20Test::SkillCheck(chosen),
                        mode: RollMode::Normal,
                        ability_modifier,
                        proficiency,
                        target: Some(Target {
                            label: TargetLabel::DifficultyClass,
                            value: i16::from(dc_or_ac),
                        }),
                        heroic_inspiration: None,
                    }),
                    eff_ability,
                    RollStyle::default(),
                )
            }
            "saving_throw" => {
                let proficiency = if sheet.saving_throw_proficiencies.contains(&ability) {
                    Proficiency::Proficient {
                        bonus: sheet.proficiency_bonus,
                    }
                } else {
                    Proficiency::None
                };
                (
                    RollRequest::D20(D20Request {
                        test: D20Test::SavingThrow(ability),
                        mode: RollMode::Normal,
                        ability_modifier: sheet.modifier(ability).unwrap_or(0),
                        proficiency,
                        target: Some(Target {
                            label: TargetLabel::DifficultyClass,
                            value: i16::from(dc_or_ac),
                        }),
                        heroic_inspiration: None,
                    }),
                    ability,
                    RollStyle::default(),
                )
            }
            "attack_roll" => {
                let eff_ability = matched_attack.map_or(ability, |attack| attack.ability);
                let attack_kind = matched_attack.map_or(AttackKind::Melee, |attack| attack.kind);
                let style = RollStyle::of(matched_attack.and_then(|attack| attack.style));
                (
                    RollRequest::D20(D20Request {
                        test: D20Test::Attack {
                            ability: eff_ability,
                            kind: attack_kind,
                            critical_from: sheet.critical_from,
                        },
                        mode: RollMode::Normal,
                        ability_modifier: sheet.modifier(eff_ability).unwrap_or(0),
                        proficiency: Proficiency::Proficient {
                            bonus: sheet.proficiency_bonus,
                        },
                        target: Some(Target {
                            label: TargetLabel::ArmorClass,
                            value: i16::from(dc_or_ac),
                        }),
                        heroic_inspiration: None,
                    }),
                    eff_ability,
                    style,
                )
            }
            _ => (
                RollRequest::D20(D20Request {
                    test: D20Test::AbilityCheck(ability),
                    mode: RollMode::Normal,
                    ability_modifier: sheet.modifier(ability).unwrap_or(0),
                    proficiency: Proficiency::None,
                    target: Some(Target {
                        label: TargetLabel::DifficultyClass,
                        value: i16::from(dc_or_ac),
                    }),
                    heroic_inspiration: None,
                }),
                ability,
                RollStyle::default(),
            ),
        };

        let attack_part = RollStyle {
            great_weapon_fighting: false,
            ..attack_style
        };
        let fallback_kit;
        let kit = match app.check_rolls() {
            Some(routes) => &routes.kit,
            None => {
                let rules = Arc::new(crate::adapters::DfRulesOwner::new(
                    crate::adapters::SeatRoster::default(),
                    crate::adapters::ActionBook::default(),
                ));
                fallback_kit = crate::adapters::RulesCheckKit::new(
                    rules,
                    Arc::new(crate::adapters::RecordedDice::from_system_entropy()),
                );
                &fallback_kit
            }
        };

        let report = if kind_key == "attack_roll" {
            kit.roll_styled(&d20_request, attack_part)
        } else {
            kit.roll(&d20_request)
        }
        .map_err(failed)?;
        let mut result = report.result;
        if exhaustion > 0 {
            apply_exhaustion_penalty(&mut result, exhaustion);
        }

        let serial = next_roll_serial();
        let roll_id = format!("narrative-seat{seat}-{serial}");
        let view = roll_view(roll_id.clone(), &d20_request, &result, false).map_err(failed)?;

        let critical = result.outcome == RollOutcome::CriticalHit;
        let damage_view = if kind_key == "attack_roll"
            && matches!(result.outcome, RollOutcome::Hit | RollOutcome::CriticalHit)
        {
            let atk_mod = i16::from(sheet.modifier(attack_ability).unwrap_or(0));
            let expr = match damage_dice {
                Some(mut custom) => {
                    if custom.modifier == 0 && atk_mod != 0 {
                        custom.modifier = atk_mod;
                    }
                    custom
                }
                None => matched_attack.map_or(
                    DiceExpression {
                        count: 1,
                        die: DieSize::D4,
                        modifier: atk_mod,
                    },
                    |attack| {
                        let mut dmg = attack.damage;
                        if attack.id == UNARMED_STRIKE {
                            dmg.modifier = dmg.modifier.max(1);
                        }
                        dmg
                    },
                ),
            };
            let damage_req = RollRequest::Dice(DiceRequest {
                role: DieRole::Damage,
                expression: expr,
                modifier_label: ModifierLabel::ability(attack_ability),
                critical,
                heroic_inspiration: None,
            });
            let dmg_report = kit
                .roll_styled(&damage_req, damage_part(attack_style))
                .map_err(failed)?;
            let dmg_id = format!("{roll_id}-damage");
            Some(roll_view(dmg_id, &damage_req, &dmg_report.result, false).map_err(failed)?)
        } else {
            None
        };

        let _ = apply(
            app,
            SceneChange::Roll {
                view: view.clone(),
                min_hold_ms: MINIMUM_ROLL_HOLD_MS,
            },
        )
        .await;
        spawn_narrative_roll_card_lifecycle(app, roll_id, damage_view.clone());

        let summary = format_narrative_roll_summary(
            label,
            target_name,
            weapon_name.or_else(|| matched_attack.map(|attack| attack.name.as_str())),
            &view,
            damage_view.as_ref(),
            critical,
        );
        Ok((view, damage_view, critical, summary))
    }

    /// Mechanically rolls SRD 5.2.1 healing dice (spell, Second Wind, or Potion of Healing) using
    /// the host's check kit and displays the resulting `RollView` dice card on TV (`ALPHA-158`).
    pub(crate) async fn resolve_narrative_healing_roll(
        app: &AppState,
        seat: u64,
        title: &str,
        expression: DiceExpression,
        modifier_label: ModifierLabel,
    ) -> Result<RollView, CheckRouteError> {
        let request = RollRequest::Dice(DiceRequest {
            role: DieRole::Healing,
            expression,
            modifier_label,
            critical: false,
            heroic_inspiration: None,
        });
        let fallback_kit;
        let kit = match app.check_rolls() {
            Some(routes) => &routes.kit,
            None => {
                let rules = Arc::new(crate::adapters::DfRulesOwner::new(
                    crate::adapters::SeatRoster::default(),
                    crate::adapters::ActionBook::default(),
                ));
                fallback_kit = crate::adapters::RulesCheckKit::new(
                    rules,
                    Arc::new(crate::adapters::RecordedDice::from_system_entropy()),
                );
                &fallback_kit
            }
        };
        let report = kit.roll(&request).map_err(failed)?;
        #[cfg(feature = "dev-surfaces")]
        crate::fixture_host::note_roll(&report.draws);

        let serial = next_roll_serial();
        let roll_id = format!("narrative-heal-seat{seat}-{serial}");
        let mut view =
            roll_view(roll_id.clone(), &request, &report.result, false).map_err(failed)?;
        if !title.trim().is_empty() {
            view.title = title.trim().to_owned();
        }

        // Best-effort TV dice card display; headless unit tests have no mounted scene.
        let _ = apply(
            app,
            SceneChange::Roll {
                view: view.clone(),
                min_hold_ms: MINIMUM_ROLL_HOLD_MS,
            },
        )
        .await;
        if let Some(routes) = app.check_rolls() {
            spawn_narrative_roll_card_lifecycle(&routes.persona.app, roll_id, None);
        }
        Ok(view)
    }
}

pub(super) async fn load_seat_or_baseline_sheet(app: &AppState, seat: u64) -> CheckSheet {
    if let Ok(file) = crate::creation::sheet_file(app, seat).await
        && let Ok(parsed) = read_sheet(&file.to_string())
    {
        return parsed;
    }
    let mut ability_modifiers = BTreeMap::new();
    for ability in Ability::ALL {
        ability_modifiers.insert(*ability, 0);
    }
    CheckSheet {
        id: format!("seat-{seat}"),
        proficiency_bonus: 2,
        ability_modifiers,
        saving_throw_proficiencies: Vec::new(),
        skill_proficiencies: Vec::new(),
        skill_expertise: Vec::new(),
        skill_totals: BTreeMap::new(),
        tool_proficiencies: Vec::new(),
        stealth_disadvantage: None,
        initiative_proficient: false,
        critical_from: 20,
        attacks: vec![unarmed_strike(0)],
        healing: Vec::new(),
        equipment: Vec::new(),
        features: Vec::new(),
        not_in_play: Vec::new(),
    }
}

/// Returns `true` when the delayed `-damage` follow-up roll card is allowed to appear on `/tv`:
/// the parent attack roll is still the active TV roll AND no 3D battle has launched (`ALPHA-163`).
pub(super) fn should_show_delayed_damage_roll(
    app: &AppState,
    roll_id: &str,
    damage_id: &str,
) -> bool {
    if app.battle_session().status().active {
        app.record_line_and_echo(format!(
            "CHECK damage_roll_suppressed roll_id={roll_id} damage_id={damage_id} \
             reason=battle_active"
        ));
        return false;
    }
    app.playground()
        .snapshot()
        .scene
        .roll
        .set_value()
        .is_some_and(|shown| shown.view.id == roll_id)
}

fn spawn_narrative_roll_card_lifecycle(
    app: &Arc<AppState>,
    roll_id: String,
    damage_view: Option<RollView>,
) {
    let weak: Weak<AppState> = Arc::downgrade(app);
    // Hold for the full call/tumble/settle/verdict lead-in + `MINIMUM_ROLL_HOLD_MS` + full
    // `ROLL_EXIT_MS` fade-out (+ 350ms network jitter buffer) so the browser plays the entire
    // smooth fade-out animation before `SceneChange::ClearRoll` removes the DOM node (`ALPHA-120`).
    const CLEAR_BUFFER_MS: u64 = 350;
    let max_verdict_ms =
        ROLL_CALL_MS + MAXIMUM_ROLL_TUMBLE_MS + ROLL_SETTLE_MS + ROLL_VERDICT_DELAY_MS;
    let total_hold_ms = max_verdict_ms
        .saturating_add(MINIMUM_ROLL_HOLD_MS)
        .saturating_add(ROLL_EXIT_MS)
        .saturating_add(CLEAR_BUFFER_MS);
    tokio::spawn(async move {
        if let Some(damage) = damage_view {
            tokio::time::sleep(Duration::from_millis(RESULT_LEAD_MS + 3_000)).await;
            let Some(app) = weak.upgrade() else {
                return;
            };
            if !should_show_delayed_damage_roll(&app, &roll_id, &damage.id) {
                return;
            }
            let damage_id = damage.id.clone();
            let _ = apply(
                &app,
                SceneChange::Roll {
                    view: damage,
                    min_hold_ms: MINIMUM_ROLL_HOLD_MS,
                },
            )
            .await;
            tokio::time::sleep(Duration::from_millis(total_hold_ms)).await;
            if let Some(app) = weak.upgrade()
                && app
                    .playground()
                    .snapshot()
                    .scene
                    .roll
                    .set_value()
                    .is_some_and(|shown| shown.view.id == damage_id)
            {
                let _ = apply(&app, SceneChange::ClearRoll {}).await;
            }
        } else {
            tokio::time::sleep(Duration::from_millis(total_hold_ms)).await;
            if let Some(app) = weak.upgrade()
                && app
                    .playground()
                    .snapshot()
                    .scene
                    .roll
                    .set_value()
                    .is_some_and(|shown| shown.view.id == roll_id)
            {
                let _ = apply(&app, SceneChange::ClearRoll {}).await;
            }
        }
    });
}

fn format_narrative_roll_summary(
    label: &str,
    target_name: Option<&str>,
    weapon_name: Option<&str>,
    view: &RollView,
    damage: Option<&RollView>,
    critical: bool,
) -> String {
    let d20 = view
        .dice
        .iter()
        .find(|die| die.kept)
        .map_or(0, |die| die.face);
    let modifier: i32 = view.modifiers.iter().map(|entry| entry.value).sum();
    let mod_text = if modifier >= 0 {
        format!("+{modifier}")
    } else {
        format!("{modifier}")
    };
    let target_text = view.target.as_ref().map_or_else(String::new, |target| {
        format!(" vs {} {}", target.label, target.value)
    });
    let outcome_text = view.outcome.map_or("Rolled", |outcome| match outcome {
        df_playground::fixture::RollOutcome::Success => "Success",
        df_playground::fixture::RollOutcome::Failure => "Failure",
        df_playground::fixture::RollOutcome::Hit => "Hit",
        df_playground::fixture::RollOutcome::Miss => "Miss",
        df_playground::fixture::RollOutcome::CriticalHit => "Critical Hit",
        df_playground::fixture::RollOutcome::Won => "Won",
        df_playground::fixture::RollOutcome::Lost => "Lost",
        df_playground::fixture::RollOutcome::Tied => "Tied",
    });
    let mut context = view.title.clone();
    if let Some(weapon) = weapon_name.filter(|w| !w.trim().is_empty()) {
        context.push_str(&format!(" ({})", weapon.trim()));
    }
    if let Some(target) = target_name.filter(|t| !t.trim().is_empty()) {
        context.push_str(&format!(" against {}", target.trim()));
    }
    let clean_label = label.trim();
    let header = if clean_label.is_empty()
        || context
            .to_ascii_lowercase()
            .contains(&clean_label.to_ascii_lowercase())
    {
        context
    } else {
        format!("{context} — {clean_label}")
    };
    let mut text = format!(
        "{header}: rolled d20({d20}) {mod_text} = {}{target_text} ({outcome_text})",
        view.total
    );
    if let Some(dmg) = damage {
        let faces: Vec<String> = dmg.dice.iter().map(|die| die.face.to_string()).collect();
        let crit_note = if critical { " [CRITICAL]" } else { "" };
        text.push_str(&format!(
            ". Damage dealt: {} (dice [{}]){crit_note}",
            dmg.total,
            faces.join("+")
        ));
    }
    text
}
