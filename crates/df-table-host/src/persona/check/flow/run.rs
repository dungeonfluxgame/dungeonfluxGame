//! Full check run orchestration: judge, DM fallback call, dice draw, TV card display, and damage.

use df_playground::fixture::RollView;
use df_playground::scene::SceneChange;
use df_rules::influence::{
    InfluenceOutcome, ModeSource, difficulty_class as influence_dc,
    roll_mode as influence_roll_mode,
};
use df_rules::roll::{
    RollMode, RollOutcome, RollRequest, RollResult, RollStyle, Skill, Target, TargetLabel,
    apply_exhaustion_penalty,
};

use super::super::judge::{combined_mode, judge_check, sheet_modes};
use super::super::limits::{HOLD_AFTER_LINE_MS, RESULT_LEAD_MS, RESULT_SLACK_MS};
use super::super::lines::{LineJob, LineMoment, ResultFacts, compose_line};
use super::super::numbers::spoken_call;
use super::super::pending::{RollWait, pending_of};
use super::super::request::{
    CheckCall, CheckError, CheckJudged, CheckKind, CheckReason, CheckRouteError, CheckRun,
    CheckRunRequest, CheckSheet, CheckTimes, CheckVerdict, DcBand, Feasibility, Initiator,
    ModeGround, RolledCheck, RolledDamage, mode_key,
};
use super::super::rolling::{hit_damage, roll_request};
use super::super::routes::CheckRoutes;
use super::super::view::{roll_view, tool_title};
use super::super::vitals;
use super::context::{
    hero_has_non_proficient_armor, hydrate_live_context, rolling_seat, scene_creatures_here,
};
use super::influence::{
    SocialInfluenceContext, SocialRunPlan, parse_attitude, resolve_social_influence,
};
use super::pacer::{Pacer, apply, damage_part, failed, next_roll_serial};
use super::wording::{
    Lines, Shown, call_facts, call_fields, cue, damage_facts, heard_out_ms, prepare_wording,
    read_and_hold, record_read_length, word_result,
};

/// The dice of a roll: its result, the damage a hit dealt, the card and when they were drawn.
pub(super) struct Drawn {
    pub(super) result: RollResult,
    pub(super) damage: Option<(RollRequest, RollResult)>,
    view: RollView,
    drawn_ms: u64,
}

/// Draws the dice of `roll` (and a hit's damage) and makes its card, named `id`.
fn draw<P: Pacer>(
    routes: &CheckRoutes,
    pacer: &P,
    (request, call): (&CheckRunRequest, &CheckCall),
    roll: &RollRequest,
    id: String,
) -> Result<Drawn, CheckRouteError> {
    let style = attack_style(call, &request.judge.sheet);
    let attack_part = RollStyle {
        great_weapon_fighting: false,
        ..style
    };
    let rolled = match call.kind {
        CheckKind::AttackRoll => routes.kit.roll_styled(roll, attack_part),
        CheckKind::Damage => routes.kit.roll_styled(roll, damage_part(style)),
        _ => routes.kit.roll(roll),
    };
    let report = rolled.map_err(failed)?;
    #[cfg(feature = "dev-surfaces")]
    crate::fixture_host::note_roll(&report.draws);
    let mut result = report.result;
    if call.kind.is_d20()
        && let Some(exhaustion) = request
            .judge
            .live_context
            .as_ref()
            .map(|ctx| ctx.exhaustion)
            .filter(|level| *level > 0)
    {
        apply_exhaustion_penalty(&mut result, exhaustion);
    }
    let damage = damage_of_hit(routes, call, &request.judge.sheet, &result)?;
    let drawn_ms = pacer.elapsed_ms();
    let mut view =
        roll_view(id, roll, &result, call.kind == CheckKind::Contested).map_err(failed)?;
    // A tool check is an ability check the card names by its tool: `Thieves' Tools (Dexterity)`.
    if let Some(title) = tool_title(call) {
        view.title = title;
    }
    Ok(Drawn {
        result,
        damage,
        view,
        drawn_ms,
    })
}

/// The dungeon master's own call when the judge called none for the test the scenario authored
/// (`request.judge.intent`) and set a difficulty for (`request.dc`): the scenario has decided there
/// are stakes, so the test is rolled anyway, as a narrator's obstacle, at that band, its mode only
/// what the sheet's own rules give (`judge::sheet_modes`). An ability check, a saving throw, or a
/// tool check with the tool the scenario names (`request.tool`, a catalog tool: its proficiency
/// and a skill used with it count as on any tool check). A weapon's test is never made up. None
/// when the judge called a roll, nothing was authored, the test was already rolled here
/// (`AlreadyChecked`), or the judge determined the action is impossible (`ImpossibleNoCheck`,
/// `PhysicallyImpossible`, or `SociallyUnwilling`).
#[cfg(all(test, feature = "dev-surfaces"))]
pub(in crate::persona::check) fn dm_called(
    judged: &CheckJudged,
    request: &CheckRunRequest,
) -> Option<CheckJudged> {
    dm_called_with(judged, request, false)
}

fn dm_called_with(
    judged: &CheckJudged,
    request: &CheckRunRequest,
    non_proficient_armor: bool,
) -> Option<CheckJudged> {
    if judged.verdict.call.is_some() {
        return None;
    }
    if judged.verdict.reason == CheckReason::AlreadyChecked
        || judged.verdict.reason.is_impossible()
        || matches!(
            judged.verdict.feasibility,
            Feasibility::PhysicallyImpossible | Feasibility::SociallyUnwilling
        )
    {
        return None;
    }
    let (intent, dc_band) = (request.judge.intent.as_ref()?, request.dc?);
    let uses = match intent.kind {
        CheckKind::AbilityCheck | CheckKind::SavingThrow => None,
        CheckKind::ToolCheck => {
            let tool = request.tool.as_deref()?;
            df_rules::hero::Tool::from_key(tool)?;
            Some(tool.to_owned())
        }
        _ => return None,
    };
    let ability = intent.ability.or(intent.skill.map(Skill::ability))?;
    let rules = sheet_modes(
        intent.kind,
        Some(ability),
        intent.skill,
        uses.as_deref(),
        &request.judge.sheet,
        non_proficient_armor,
    );
    let (mode, grounds) = combined_mode(RollMode::Normal, ModeGround::None, rules);
    Some(CheckJudged {
        verdict: CheckVerdict {
            feasibility: Feasibility::Uncertain,
            initiator: Initiator::Narrator,
            reason: CheckReason::NarratorObstacle,
            call: Some(CheckCall {
                kind: intent.kind,
                ability: Some(ability),
                skill: intent.skill,
                dc_band: Some(dc_band),
                mode,
                grounds,
                feature_id: None,
                uses,
                attack_mode: None,
                target_ac: None,
            }),
        },
        retried: judged.retried,
        duration_ms: judged.duration_ms,
        designed: judged.designed.clone(),
    })
}

/// Runs the check `request` asks for: judged, called, rolled, shown, read and cleared. When a seat
/// plays the character, the call is said and the table waits for the player to roll
/// (`pending`) before the dice are drawn; otherwise the dice are drawn at once and the result is
/// worded while the call is said.
pub(in crate::persona::check) async fn run_check<P: Pacer>(
    routes: &CheckRoutes,
    pacer: &P,
    request: &CheckRunRequest,
) -> Result<CheckRun, CheckRouteError> {
    let app = &routes.persona.app;
    let mut hydrated = request.clone();
    let non_proficient_armor = if hydrated.judge.live_context.is_none() {
        let (live_ctx, non_prof) = hydrate_live_context(app, &hydrated.judge.character).await;
        if let Some(ctx) = live_ctx {
            hydrated.judge.live_context = Some(ctx);
        }
        non_prof
    } else {
        hero_has_non_proficient_armor(app, &hydrated.judge.character).await
    };
    if hydrated.judge.scene_creatures.is_empty() {
        let present = scene_creatures_here(app, &hydrated.judge.character).await;
        if !present.is_empty() {
            hydrated.judge.scene_creatures = present;
        }
    }
    let request = &hydrated;

    let judged = judge_check(app, &routes.persona.text, &request.judge).await?;
    let mut judged = match dm_called_with(&judged, request, non_proficient_armor) {
        Some(called) => {
            let call = called.verdict.call.as_ref();
            app.record_line(format!(
                "CHECK called_by_dm character={} kind={} skill={} tool={} dc={} judge_reason={}",
                request.judge.character,
                call.map_or("-", |call| call.kind.key()),
                call.and_then(|call| call.skill).map_or("-", Skill::key),
                call.and_then(|call| call.uses.as_deref()).unwrap_or("-"),
                call.and_then(|call| call.dc_band).map_or(0, DcBand::value),
                judged.verdict.reason.key()
            ));
            called
        }
        None => judged,
    };

    // Route SRD 5.2.1 p. 184 social Influence verdicts through `resolve_social_influence` and the
    // shared `InfluenceLockouts` table on `CheckRoutes`.
    let social_plan = if matches!(
        judged.verdict.feasibility,
        Feasibility::SociallyUnwilling | Feasibility::SociallyHesitant
    ) {
        let live = request.judge.live_context.as_ref();
        let target_id = live
            .and_then(|ctx| ctx.social_target_id.clone())
            .unwrap_or_else(|| "social_target".to_owned());
        let topic = live
            .and_then(|ctx| ctx.social_topic.clone())
            .or_else(|| request.judge.place.clone())
            .unwrap_or_else(|| "request".to_owned());
        let attitude = parse_attitude(live.and_then(|ctx| ctx.social_target_attitude.as_deref()));
        let target_intelligence = live.and_then(|ctx| ctx.social_target_int).unwrap_or(10);
        let now_game_secs = routes.now_game_secs();
        if judged.verdict.feasibility == Feasibility::SociallyUnwilling {
            let ctx = SocialInfluenceContext {
                character: &request.judge.character,
                target_id: &target_id,
                topic: &topic,
                attitude,
                target_intelligence,
                now_game_secs,
                extra_sources: &[],
            };
            let _ = routes
                .with_influence_lockouts(|lockouts| {
                    resolve_social_influence(
                        &judged.verdict,
                        &request.judge.sheet,
                        &ctx,
                        lockouts,
                        &[],
                    )
                })
                .map_err(failed)?;
            app.record_line(format!(
                "CHECK skipped character={} reason={}",
                request.judge.character,
                judged.verdict.reason.key()
            ));
            return Ok(CheckRun {
                judged,
                rolled: None,
            });
        }
        // SociallyHesitant: check 24-hour lockout BEFORE rolling or speaking.
        if let Some(remaining_secs) = routes.with_influence_lockouts(|lockouts| {
            lockouts.remaining_secs(&request.judge.character, &target_id, &topic, now_game_secs)
        }) {
            return Err(failed(CheckError::InfluenceLockedOut {
                target: target_id,
                remaining_secs,
            }));
        }
        let extra_sources = judged
            .verdict
            .call
            .as_ref()
            .filter(|call| call.mode != RollMode::Normal)
            .map(|call| {
                vec![ModeSource {
                    advantage: call.mode == RollMode::Advantage,
                    label: call.grounds.key().to_owned(),
                }]
            })
            .unwrap_or_default();
        let dc = influence_dc(target_intelligence);
        Some(SocialRunPlan {
            target_id,
            topic,
            attitude,
            target_intelligence,
            now_game_secs,
            extra_sources,
            dc,
        })
    } else {
        None
    };

    let Some(mut call) = judged.verdict.call.clone() else {
        app.record_line(format!(
            "CHECK skipped character={} reason={}",
            request.judge.character,
            judged.verdict.reason.key()
        ));
        return Ok(CheckRun {
            judged,
            rolled: None,
        });
    };
    if let Some(social) = &social_plan {
        let mode = influence_roll_mode(social.attitude, &social.extra_sources);
        call.grounds = match mode {
            RollMode::Advantage => {
                if call.grounds.mode() == RollMode::Advantage {
                    call.grounds
                } else {
                    ModeGround::FavorableCircumstance
                }
            }
            RollMode::Disadvantage => {
                if call.grounds.mode() == RollMode::Disadvantage {
                    call.grounds
                } else {
                    ModeGround::UnfavorableCircumstance
                }
            }
            RollMode::Normal => ModeGround::None,
        };
        call.mode = mode;
        judged.verdict.call = Some(call.clone());
    }
    let mut roll =
        roll_request(&call, &request.judge.sheet, request.inspiration).map_err(failed)?;
    if let (Some(social), RollRequest::D20(d20)) = (&social_plan, &mut roll) {
        d20.target = Some(Target {
            label: TargetLabel::DifficultyClass,
            value: i16::from(social.dc),
        });
    }
    let serial = next_roll_serial();
    let subject = request
        .judge
        .station
        .as_ref()
        .map_or(request.judge.character.as_str(), |station| {
            station.id.as_str()
        });
    let id = format!("check-{subject}-{serial}");
    let seated = rolling_seat(app, &request.judge.character).await;
    // A use of a limited feature with none left is refused before anything is said or rolled.
    if let Some((_, hero)) = seated {
        vitals::refusal_before(app, hero, &call)
            .await
            .map_err(failed)?;
    }
    let seat = seated.map(|(seat, _)| seat);
    let wording = prepare_wording(routes, request, &judged, &call, &roll).await?;
    let said_before = routes.said_before();
    let called_job = LineJob {
        app,
        route: &wording.route,
        names: &wording.names,
        facts: &wording.called,
        said_before: &said_before,
        budget: routes.line_budget,
    };
    // The call is worded first. The result is worded after it exists, told it as said, so it
    // neither repeats the call nor waits for the dice.
    let worded_call = compose_line(&called_job, spoken_call(&roll)).await?;
    routes.remember(worded_call.flourish());
    let said_with_call = routes.said_before();
    let say_call = async {
        let line = worded_call.text();
        let voice = cue(routes, &line, request.speak).await?;
        let at_ms = pacer.elapsed_ms();
        let (kind, skill, dc) = call_fields(&call);
        app.record_line(format!(
            "CHECK called at_ms={at_ms} kind={kind} skill={skill} dc={dc} mode={} grounds={} \
             voice={}",
            mode_key(call.mode),
            call.grounds.key(),
            voice.key()
        ));
        pacer.sleep_until_ms(at_ms + heard_out_ms(&line)).await;
        Ok::<_, CheckRouteError>((line, voice, at_ms))
    };
    let result_facts = |drawn: &Drawn| {
        (
            call_facts(
                request,
                &judged,
                &call,
                &roll,
                LineMoment::Result,
                Some(ResultFacts::of(&drawn.result)),
            ),
            drawn
                .damage
                .as_ref()
                .map(|dealt| damage_facts(request, &judged, dealt)),
        )
    };
    let ((called_line, called_voice, called_ms), drawn, (result_line, damage_line)) = match seat {
        None => {
            // The host rolls: the dice are drawn at once, and the result is worded while the
            // call is said.
            let drawn = draw(routes, pacer, (request, &call), &roll, id)?;
            let (result, damage) = result_facts(&drawn);
            let result_job = LineJob {
                facts: &result,
                said_before: &said_with_call,
                ..called_job
            };
            let (said, worded) = tokio::try_join!(
                say_call,
                word_result(routes, result_job, damage.as_ref(), &roll, &drawn)
            )?;
            (said, drawn, worded)
        }
        Some(seat) => {
            let said = say_call.await?;
            // The player rolls: the call waits on their seat until they do, with no deadline.
            // Nobody rolls in their place; a seat that no longer plays the hero, or whose player
            // left the game, ends the check.
            let pending = pending_of(id.clone(), &call, &roll);
            let character = request.judge.character.as_str();
            let waited = routes
                .pending
                .wait(app, (seat, pending), routes.roll_watch, || async move {
                    // Looking also notices a seat gone for good while every phone is silent.
                    if let Err(error) = crate::seat::presence::sweep_now(app).await {
                        app.record_line(format!(
                            "CHECK presence_unavailable error={}",
                            error.key()
                        ));
                    }
                    !app.seats().presence().has_left(seat)
                        && rolling_seat(app, character)
                            .await
                            .is_some_and(|(playing, _)| playing == seat)
                })
                .await;
            if waited == RollWait::Withdrawn {
                return Err(failed(CheckError::RollWithdrawn { seat }));
            }
            let drawn = draw(routes, pacer, (request, &call), &roll, id)?;
            let (result, damage) = result_facts(&drawn);
            let result_job = LineJob {
                facts: &result,
                said_before: &said_with_call,
                ..called_job
            };
            let worded = word_result(routes, result_job, damage.as_ref(), &roll, &drawn).await?;
            (said, drawn, worded)
        }
    };
    let Drawn {
        result,
        damage,
        view,
        drawn_ms,
    } = drawn;
    // Record SRD 5.2.1 p. 184 Influence resolution and 24-hour retry lockout on failure.
    if let Some(social) = &social_plan {
        let faces: Vec<u8> = result
            .dice
            .iter()
            .filter_map(|die| u8::try_from(die.face).ok())
            .collect();
        let ctx = SocialInfluenceContext {
            character: &request.judge.character,
            target_id: &social.target_id,
            topic: &social.topic,
            attitude: social.attitude,
            target_intelligence: social.target_intelligence,
            now_game_secs: social.now_game_secs,
            extra_sources: &social.extra_sources,
        };
        routes
            .with_influence_lockouts(|lockouts| {
                let resolved = resolve_social_influence(
                    &judged.verdict,
                    &request.judge.sheet,
                    &ctx,
                    lockouts,
                    &faces,
                )?;
                if resolved.outcome == InfluenceOutcome::Failure
                    || result.outcome == RollOutcome::Failure
                {
                    lockouts.record_failure(
                        &request.judge.character,
                        &social.target_id,
                        &social.topic,
                        social.now_game_secs,
                    );
                }
                Ok::<_, CheckError>(resolved)
            })
            .map_err(failed)?;
    }
    let lines = Lines {
        called: called_line,
        result: result_line,
    };
    record_read_length(app, LineMoment::Called, &lines.called);
    record_read_length(app, LineMoment::Result, &lines.result);

    let min_hold_ms = RESULT_SLACK_MS + heard_out_ms(&lines.result) + HOLD_AFTER_LINE_MS;
    let revision = apply(
        app,
        SceneChange::Roll {
            view: view.clone(),
            min_hold_ms,
        },
    )
    .await?;
    let shown = Shown {
        shown_ms: pacer.elapsed_ms(),
        min_hold_ms,
    };
    app.record_line(format!(
        "CHECK rolled at_ms={} drawn_ms={drawn_ms} dice={} total={} outcome={} natural={}",
        shown.shown_ms,
        view.dice.len(),
        view.total,
        result.outcome.key(),
        result.natural.key()
    ));
    app.record_line(format!(
        "CHECK shown at_ms={} id={} revision={revision} min_hold_ms={min_hold_ms}",
        shown.shown_ms, view.id
    ));

    let held = read_and_hold(routes, pacer, &shown, &lines.result, request.speak).await;
    // The card goes whatever came of the reading, and the reading's failure is the one answered.
    let cleared = apply(app, SceneChange::ClearRoll {}).await;
    let (result_voice, result_start_ms, result_end_ms) = held?;
    cleared?;
    let cleared_ms = pacer.elapsed_ms();
    let hold_ms = cleared_ms.saturating_sub(shown.shown_ms + RESULT_LEAD_MS);
    app.record_line(format!(
        "CHECK cleared at_ms={cleared_ms} hold_ms={hold_ms}"
    ));
    let damage = match (damage, damage_line) {
        (Some(dealt), Some(line)) => {
            Some(show_damage(routes, pacer, (&view.id, dealt), line, request.speak).await?)
        }
        _ => None,
    };
    // What the roll does to the hero's own vitals is taken once the table has seen it.
    if let Some((_, hero)) = seated {
        vitals::apply_result(app, hero, &call, &result).await;
    }
    Ok(CheckRun {
        judged,
        rolled: Some(RolledCheck {
            called_line: lines.called,
            result_line: lines.result,
            called_voice,
            result_voice,
            view,
            times: CheckTimes {
                drawn_ms,
                called_ms,
                shown_ms: shown.shown_ms,
                result_start_ms,
                result_end_ms,
                cleared_ms,
                hold_ms,
                min_hold_ms,
            },
            damage,
        }),
    })
}

/// The Fighting Style of the weapon `call` uses, as the sheet gives it (each roll takes its part).
fn attack_style(call: &CheckCall, sheet: &CheckSheet) -> RollStyle {
    RollStyle::of(
        call.uses
            .as_deref()
            .and_then(|id| sheet.attack(id))
            .and_then(|attack| attack.style),
    )
}

/// The weapon's damage the attack `call` deals when `result` hits, drawn at once from the same
/// sheet entry; a Critical Hit rolls every die twice. None for any other roll or outcome.
fn damage_of_hit(
    routes: &CheckRoutes,
    call: &CheckCall,
    sheet: &CheckSheet,
    result: &RollResult,
) -> Result<Option<(RollRequest, RollResult)>, CheckRouteError> {
    if call.kind != CheckKind::AttackRoll {
        return Ok(None);
    }
    let critical = match result.outcome {
        RollOutcome::Hit => false,
        RollOutcome::CriticalHit => true,
        _ => return Ok(None),
    };
    let request = hit_damage(call, sheet, critical).map_err(failed)?;
    let style = damage_part(attack_style(call, sheet));
    let rolled = routes.kit.roll_styled(&request, style).map_err(failed)?;
    Ok(Some((request, rolled.result)))
}

/// Shows the damage card of the attack `attack_id`, reads `line` over it, holds it until the line
/// is heard out and two seconds more, and clears it.
async fn show_damage<P: Pacer>(
    routes: &CheckRoutes,
    pacer: &P,
    (attack_id, (rolled, dealt)): (&str, (RollRequest, RollResult)),
    line: String,
    speak: bool,
) -> Result<RolledDamage, CheckRouteError> {
    let app = &routes.persona.app;
    let critical = matches!(&rolled, RollRequest::Dice(dice) if dice.critical);
    let view = roll_view(format!("{attack_id}-damage"), &rolled, &dealt, false).map_err(failed)?;
    record_read_length(app, LineMoment::Result, &line);
    let min_hold_ms = RESULT_SLACK_MS + heard_out_ms(&line) + HOLD_AFTER_LINE_MS;
    apply(
        app,
        SceneChange::Roll {
            view: view.clone(),
            min_hold_ms,
        },
    )
    .await?;
    let shown = Shown {
        shown_ms: pacer.elapsed_ms(),
        min_hold_ms,
    };
    let faces: Vec<String> = view.dice.iter().map(|die| die.face.to_string()).collect();
    app.record_line(format!(
        "CHECK damage at_ms={} dice={} total={} crit={}",
        shown.shown_ms,
        faces.join("+"),
        view.total,
        if critical { "yes" } else { "no" }
    ));
    let held = read_and_hold(routes, pacer, &shown, &line, speak).await;
    let cleared = apply(app, SceneChange::ClearRoll {}).await;
    let (voice, ..) = held?;
    cleared?;
    Ok(RolledDamage {
        line,
        voice,
        view,
        critical,
    })
}
