//! Post-wording settlement: trigger/behavior override resolution, appraisal state application,
//! quote clamping, inventory/deal booking, and safe audit formatting.

use df_content::persona::{EmotionConfig, EmotionalTrigger, Persona, PersonaState};

use crate::persona::line_judges::LineEffects;
use crate::persona::request::{BehaviorOverride, QuoteReport, SaidLine};
use crate::persona::state::{apply_appraisal, crossing_triggers, learn_names};
use crate::state::AppState;
use crate::world::settle_deal;

use super::pricing::{fill_price_slots, haggles, report_quote};
use super::schema::Answer;

/// The behavior and trigger a fired trigger forces: the first fired trigger, taking the persona's
/// own triggers, then the emotional ones, that names a behavior the persona has.
fn forced_behavior(
    own: &Persona,
    fired: &[String],
    emotional: &[&EmotionalTrigger],
) -> Option<(String, String)> {
    let has_behavior = |behavior: &str| {
        own.private_behaviors()
            .iter()
            .any(|candidate| candidate.id == behavior)
    };
    let own_triggers = own
        .private_triggers()
        .iter()
        .filter(|trigger| fired.contains(&trigger.id))
        .map(|trigger| (trigger.id.as_str(), Some(trigger.behavior.as_str())));
    let emotional_triggers = emotional
        .iter()
        .map(|trigger| (trigger.id.as_str(), trigger.behavior.as_deref()));
    own_triggers
        .chain(emotional_triggers)
        .find_map(|(id, behavior)| {
            behavior
                .filter(|behavior| has_behavior(behavior))
                .map(|behavior| (id.to_owned(), behavior.to_owned()))
        })
}

/// The behavior the line takes: a fired trigger's wins over the model's own, and the difference is
/// reported.
fn settle_behavior(
    model: Option<String>,
    forced: Option<(String, String)>,
) -> (Option<String>, Option<BehaviorOverride>) {
    match forced {
        Some((trigger, took)) if model.as_deref() != Some(took.as_str()) => (
            Some(took.clone()),
            Some(BehaviorOverride {
                model,
                trigger,
                took,
            }),
        ),
        _ => (model, None),
    }
}

/// The emotional triggers that fired: the ones the model judged by event, then the ones the state
/// held, each once.
fn fired_emotional<'a>(
    own: &'a Persona,
    by_event: &[String],
    by_state: &[&'a EmotionalTrigger],
) -> Vec<&'a EmotionalTrigger> {
    let mut fired: Vec<&EmotionalTrigger> = own
        .emotional_triggers()
        .iter()
        .filter(|trigger| by_event.contains(&trigger.id))
        .collect();
    for trigger in by_state {
        if !fired.iter().any(|seen| seen.id == trigger.id) {
            fired.push(trigger);
        }
    }
    fired
}

/// The tone of the character's strongest emotion, for a line whose appraisal gave none.
fn usual_tone(config: &EmotionConfig, state: &PersonaState) -> Option<String> {
    state
        .emotions
        .iter()
        .filter(|level| level.level > 0)
        .max_by_key(|level| level.level)
        .and_then(|level| config.definition(&level.emotion))
        .map(|definition| definition.tone.clone())
}

/// The answer's dropped entries for the log, `kind:id` joined by `|` (`-` when none): an id that is
/// not one is `?`, so no free text of the model's reaches a log line.
pub(super) fn logged_dropped(dropped: &[String]) -> String {
    if dropped.is_empty() {
        return "-".to_owned();
    }
    dropped
        .iter()
        .map(|entry| match entry.split_once(':') {
            Some((kind, id)) if df_content::world_bible::is_valid_id(id) => format!("{kind}:{id}"),
            Some((kind, _)) => format!("{kind}:?"),
            None => "?".to_owned(),
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// The line `answer` comes to: a fired trigger's behavior is taken, the quote is held inside the
/// bible's bounds, the trigger's emotion changes join the appraisal, the appraisal is taken into
/// the character's state, and what its judges found it moves (`effects`) is taken.
pub(super) fn settle(
    app: &AppState,
    own: &Persona,
    (config, by_state, present): (&EmotionConfig, &[&EmotionalTrigger], &[String]),
    (answer, effects, due_change): (Answer, LineEffects, Option<u64>),
    retried_for: Option<String>,
) -> SaidLine {
    let emotional = fired_emotional(own, &answer.fired_emotional, by_state);
    let forced = forced_behavior(own, &answer.fired_triggers, &emotional);
    let (behavior, behavior_override) = settle_behavior(answer.behavior, forced);
    // A trigger the model judged fired by the event adds its changes now. One that fires by state
    // keeps its stance while its condition holds, but its changes are felt once, on the line that
    // carries the feeling over its level, never again on every line (irritation that feeds itself
    // would never fade).
    let mut appraisal = answer.appraisal;
    for trigger in emotional
        .iter()
        .filter(|trigger| answer.fired_emotional.contains(&trigger.id))
    {
        appraisal.emotions.extend(trigger.sets.iter().cloned());
    }
    for trigger in crossing_triggers(app, own, &appraisal) {
        if !answer.fired_emotional.contains(&trigger.id) {
            appraisal.emotions.extend(trigger.sets.iter().cloned());
        }
    }
    let mut dropped = answer.dropped;
    // Each lot by its place in the line's quotes, so a price slot names the lot the model meant
    // even when an invalid one before it is dropped; a slot fills with the total actually held.
    let lots: Vec<Option<QuoteReport>> = answer
        .quotes
        .into_iter()
        .map(|record| report_quote(app, own.id().as_str(), record, &mut dropped))
        .collect();
    // A lot the bible's stall prices is held inside its bounds; one of the speaker's own stock is
    // its stock price, unless the line counters open terms.
    let haggling = haggles(&effects);
    let held_cp: Vec<Option<u64>> = lots
        .iter()
        .map(|lot| {
            lot.as_ref().map(|lot| match lot.bounds {
                Some(bounds) => u64::from(bounds.clamped_total_cp),
                None => (!haggling)
                    .then(|| {
                        crate::world::inventory::stock_total_cp(
                            app,
                            own.id().as_str(),
                            &lot.item,
                            lot.qty,
                        )
                    })
                    .flatten()
                    .unwrap_or(lot.proposed_total_cp),
            })
        })
        .collect();
    // `say_line` let through only a line whose slots fill (`quoted_totals`), and a lot held
    // differs from the one quoted only in its amount.
    let line = fill_price_slots(app, &answer.line, &held_cp, due_change).unwrap_or(answer.line);
    let quotes: Vec<QuoteReport> = lots.into_iter().flatten().collect();
    learn_names(app, own, &answer.names_learned);
    let mut inventory = crate::world::take_judged_changes(
        app,
        own.id().as_str(),
        &effects.inventory_changes,
        present,
    );
    if !effects.deal_entries.is_empty() {
        app.record_line(format!(
            "PERSONA deal_entries id={} deal={} moved_by_deal={}",
            own.id(),
            effects.deal.as_ref().map_or("-", |deal| deal.state.key()),
            effects.deal_entries.join("|")
        ));
    }
    if let Some(deal) = &effects.deal {
        inventory.extend(settle_deal(app, own.id().as_str(), deal, present));
    }
    let state = apply_appraisal(app, own, &appraisal);
    let tone = appraisal
        .tone
        .clone()
        .or_else(|| usual_tone(config, &state));
    SaidLine {
        line,
        behavior,
        fired_triggers: answer.fired_triggers,
        fired_emotional_triggers: emotional.iter().map(|trigger| trigger.id.clone()).collect(),
        state_triggered: by_state.iter().map(|trigger| trigger.id.clone()).collect(),
        behavior_override,
        revealed_secrets: answer.revealed_secrets,
        quotes,
        leak_suspect: answer.leak_suspect,
        gaps: answer.gaps,
        appraisal,
        dropped,
        tone,
        repeats_recent: answer.repeat.is_some(),
        repeat_retried: retried_for.is_some(),
        retry_reason: retried_for,
        names_learned: answer.names_learned,
        inventory,
        declared: answer.declared,
        state,
        model_ms: 0,
        total_ms: 0,
    }
}
