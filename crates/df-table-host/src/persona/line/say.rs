//! Single-line generation orchestration: asking the model, running reveal/slot/deal/quote retry
//! loops, settling effects, and recording the audit line.

use serde_json::{Value, json};
use tokio::time::Instant;

use df_content::persona::privacy::{LEAK_REPORT_INSTRUCTION, with_leak_report};
use df_content::persona::{BriefScope, Persona, PersonaBrief};

use crate::persona::declare::{DECLARE_INSTRUCTION, add_declared_to, declared_miss};
use crate::persona::generate::{ShownScene, compact, operation_key, other_personas, text_request};
use crate::persona::handles::Handles;
use crate::persona::line_judges::{LineOccasion, SaidWords, judge_effects};
use crate::persona::request::{LineError, PersonaError, SaidLine, SayExpect};
use crate::persona::reveal::{RevealQuestion, early_reveals, revealable_of, still_told};
use crate::persona::state::{load_state, state_triggers};
use crate::state::AppState;
use crate::text::TextRoute;

use super::facts::{due_change, live_facts, present_speakers, stable_facts, trade_of};
use super::pricing::{
    DealMismatch, deal_mismatch, haggles, price_slot_miss, quote_retry_reason, quoted_totals,
    slot_amounts, stock_misquote,
};
use super::prompts::{
    GIVEN_INSTRUCTION, KEEP_BACK_MARK, LINE_OUTPUT_NAME, Occasion, SAY_INSTRUCTION,
    TRADE_FACTS_INSTRUCTION, keep_back_reason,
};
use super::schema::{Answer, Lists, emotion_config, line_schema, read_line, with_ids};
use super::settle::{logged_dropped, settle};

/// Asks the line question once and reads the answer; the time it took, in milliseconds, comes
/// with it.
async fn ask_line(
    route: &TextRoute,
    own: &Persona,
    facts: Value,
    schema: Value,
    lists: &Lists<'_>,
    (declaring, given, dealing): (bool, bool, bool),
) -> Result<(Answer, u64), PersonaError> {
    let declared = if declaring { DECLARE_INSTRUCTION } else { "" };
    let given = if given { GIVEN_INSTRUCTION } else { "" };
    let trade = if dealing { TRADE_FACTS_INSTRUCTION } else { "" };
    let instruction = [
        SAY_INSTRUCTION,
        trade,
        declared,
        given,
        LEAK_REPORT_INSTRUCTION,
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" ");
    let request = text_request(
        route.profile(),
        &instruction,
        facts,
        LINE_OUTPUT_NAME,
        schema,
    );
    let key = operation_key("say")?;
    let started = Instant::now();
    let answer = route
        .ask(&key, &request, |answer| read_line(answer, own, lists))
        .await?
        .value;
    Ok((answer, millis(started)))
}

pub(in crate::persona) fn millis(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// One line from `own`, a checked character of `scene`, on `occasion`: the character's own brief,
/// the listener brief of each other cast member that has a persona, the state and the world as
/// this character sees it. A line that the model says repeats `recent` is worded once more with
/// the reason; the second is kept whatever it says. The appraisal is then taken into the state.
pub(in crate::persona) async fn say_line(
    app: &AppState,
    route: &TextRoute,
    scene: &ShownScene,
    own: &Persona,
    occasion: Occasion<'_>,
) -> Result<SaidLine, PersonaError> {
    let started = Instant::now();
    let character = own.id().as_str();
    let state = load_state(app, character);
    let others = other_personas(app, scene, character).await?;
    let present_ids = present_speakers(scene, character, occasion.asked_by);
    let party = crate::seat::routes::party_personas(app).await;
    let handles = Handles::new(
        &state,
        &party,
        present_ids
            .iter()
            .map(String::as_str)
            .chain(others.iter().map(|persona| persona.id().as_str())),
    );
    let listeners: Vec<PersonaBrief> = others
        .iter()
        .map(|persona| handles.listener_brief(persona.brief(BriefScope::Listener)))
        .collect();
    // Who asks, as this character sees them, for the reveal judge.
    let asker: Option<PersonaBrief> = occasion
        .asked_by
        .and_then(|asker| others.iter().find(|persona| persona.id().as_str() == asker))
        .map(|persona| handles.listener_brief(persona.brief(BriefScope::Listener)));
    let config = emotion_config(app);
    let by_state = state_triggers(own, &state);
    let present: Vec<String> = present_ids.iter().map(|id| handles.shown(id)).collect();
    let world = crate::world::context_for_viewer(app, own.voice_packs(), character)?;
    let guides = (config.appraisal_guide.as_slice(), config.conduct.as_slice());
    let stable = stable_facts(own, guides, world, listeners, &handles);
    let behavior_ids = own
        .private_behaviors()
        .iter()
        .map(|item| item.id.as_str())
        .collect();
    let mut schema = with_leak_report(line_schema(&config, behavior_ids));
    if occasion.declare {
        add_declared_to(&mut schema);
    }
    let lists = Lists {
        config: &config,
        present: &present,
    };
    let mut model_ms = 0;
    let mut retry_reason = None;
    // Whether the line was worded again for a reason of its own (a secret, its intent, a repeat, a
    // price), which is done once.
    let mut line_retried = false;
    let shown_recent: Vec<String> = occasion
        .recent
        .iter()
        .map(|line| handles.recent_line(line))
        .collect();
    let shown_asked = occasion.asked_by.map(|id| handles.shown(id));
    // The secrets of this character the story's play has made revealable since its strike.
    let revealable = revealable_of(app, character);
    // The secrets a wording let out before their conditions held: the wording made after it is
    // read for them again, whatever it reports of itself. An earlier line for this may have
    // been refused for telling some (live run 6: asked again blind, the speaker told the same
    // secret three times): this one is worded without them from the start.
    let mut kept_back: Vec<String> = occasion
        .keep_back
        .iter()
        .filter(|id| own.private_secrets().iter().any(|secret| &secret.id == *id))
        .filter(|id| !revealable.contains(*id))
        .cloned()
        .collect();
    if !kept_back.is_empty() {
        let ids: Vec<&str> = kept_back.iter().map(String::as_str).collect();
        retry_reason = Some(keep_back_reason(&ids));
        app.record_line(format!(
            "PERSONA reveal_kept_back id={character} secrets={}",
            kept_back.len()
        ));
    }
    let inventory = crate::world::inventory_of(app, character);
    // Whoever here holds anything may trade: their carrying capacity is read before the trade's
    // facts, so terms that would load a hero past it show as refused and never settle.
    let holders: Vec<String> = present_ids
        .iter()
        .map(String::as_str)
        .chain([character])
        .filter(|id| !crate::world::inventory_of(app, id).is_empty())
        .map(str::to_owned)
        .collect();
    app.deals().weigh(app, &holders).await;
    let trade = trade_of(
        app,
        (character, &inventory),
        &present_ids,
        occasion.asked_by,
        &handles,
    );
    // Whether the line was worded again because it claimed a trade that does not go through, and
    // because it quoted its own wares off their stock price.
    let mut deal_retried = false;
    let mut quote_retried = false;
    // Whether the line was worded again because a price slot of it could not be filled.
    let mut slots_retried = false;
    // The change the open terms with someone here would give back if they settled now: the one
    // figure the line's `{change}` may say.
    let due_change = due_change(app, character, &present_ids);
    let (answer, effects) = loop {
        let answer = loop {
            let mut now = live_facts(
                &occasion,
                (&state, &handles, &inventory),
                &by_state,
                (&present, &revealable),
                retry_reason.as_deref(),
            );
            if occasion.declare {
                now["declare"] = json!(true);
            }
            if let Some(given) = occasion.given {
                now["given_line"] = json!(given);
            }
            if let Some(trade) = &trade {
                now["others_inventory"] = json!(trade.others);
                now["open_deals"] = json!(trade.open_deals);
                now["settled_deals"] = json!(trade.settled_deals);
                now["prices"] = json!(trade.prices);
            }
            let facts = compact(json!({ "context": stable.clone(), "now": now }));
            let (answer, took) = ask_line(
                route,
                own,
                facts,
                schema.clone(),
                &lists,
                (occasion.declare, occasion.given.is_some(), trade.is_some()),
            )
            .await?;
            let answer = with_ids(answer, &handles);
            model_ms += took;
            // A secret the line lets out is weighed against its reveal conditions (`reveal.rs`), on
            // what this character was shown (handles, never ids it has not learned), unless the
            // story's play has already made it revealable.
            let question = RevealQuestion {
                secrets: own
                    .private_secrets()
                    .iter()
                    .filter(|secret| answer.revealed_secrets.contains(&secret.id))
                    .filter(|secret| !revealable.contains(&secret.id))
                    .collect(),
                recent: &shown_recent,
                asked_by: shown_asked.as_deref(),
                asker: asker.as_ref(),
                situation: occasion.situation,
            };
            let mut early = early_reveals(app, route, character, &question).await?;
            // The model that words a line says itself what it reveals: a second wording that
            // reports nothing but still tells the secret would pass unjudged (live run 4), so it
            // is read for the secrets it was told to keep back.
            let unreported: Vec<_> = own
                .private_secrets()
                .iter()
                .filter(|secret| kept_back.contains(&secret.id))
                .filter(|secret| !early.iter().any(|(id, _)| id == &secret.id))
                .collect();
            for told in still_told(app, route, character, (&answer.line, &unreported)).await? {
                early.push((told, String::new()));
            }
            kept_back = early.iter().map(|(id, _)| id.clone()).collect();
            // A second wording that still lets a secret out early is refused, never released.
            if !early.is_empty() && line_retried {
                return Err(PersonaError::AnswerRefused {
                    replayed: false,
                    cause: LineError::Malformed {
                        detail: format!(
                            "the line still lets a secret out before its conditions hold \
                             ({KEEP_BACK_MARK}{})",
                            kept_back.join(",")
                        ),
                    }
                    .into(),
                });
            }
            // The retry names only the character's own secrets, never the judge's words.
            let early = (!early.is_empty()).then(|| {
                let ids: Vec<&str> = early.iter().map(|(id, _)| id.as_str()).collect();
                keep_back_reason(&ids)
            });
            // One more wording when the line lets a secret out too early, misses its intent,
            // repeats itself, or states a total the stall would not charge (the spoken number and
            // the held quote would disagree).
            // Given words cannot be worded again: only what they are judged to do can be.
            let rewordable = occasion.given.is_none();
            let reason = early
                .or_else(|| declared_miss(occasion.declare, answer.declared.as_ref(), &inventory))
                .or_else(|| answer.intent_miss.clone().filter(|_| rewordable))
                .or_else(|| answer.repeat.clone().filter(|_| rewordable))
                .or_else(|| answer.slot_miss.clone().filter(|_| rewordable))
                .or_else(|| quote_retry_reason(app, own.id().as_str(), &answer.quotes));
            match (reason, line_retried) {
                (Some(reason), false) => {
                    line_retried = true;
                    retry_reason = Some(reason);
                }
                _ => break answer,
            }
        };
        // A declaration that still names what the character does not hold is refused, never shown.
        if let Some(detail) = declared_miss(occasion.declare, answer.declared.as_ref(), &inventory)
        {
            return Err(crate::persona::declare::refused(detail));
        }
        // A price slot the line cannot fill is worded again once with why, and a line whose slots
        // still cannot be filled is refused, never shown with a brace in it (given words have no
        // slots to fill).
        if occasion.given.is_none()
            && slot_amounts(&answer.line, &quoted_totals(&answer.quotes), due_change).is_none()
        {
            let why = price_slot_miss(&answer.line, answer.quotes.len()).unwrap_or_else(|| {
                "a price slot cannot be filled: {change} is only for the change open terms give \
                 back when they settle (change_cp in now.open_deals), and a lot slot names a lot \
                 your quotes hold with its item and quantity"
                    .to_owned()
            });
            app.record_line(format!(
                "PERSONA price_slots_unfilled id={character} reworded={}",
                if slots_retried { "no" } else { "yes" }
            ));
            if slots_retried {
                return Err(PersonaError::AnswerRefused {
                    replayed: false,
                    cause: LineError::Malformed {
                        detail: format!("the line's price slots cannot be filled: {why}"),
                    }
                    .into(),
                });
            }
            slots_retried = true;
            retry_reason = Some(why);
            continue;
        }
        // Given words are the line as they were said, whatever the answer wrote in their place.
        let answer = match occasion.given {
            Some(given) => Answer {
                line: given.trim().to_owned(),
                ..answer
            },
            None => answer,
        };
        // What the words move, judged once they exist: what the character carries, and a trade.
        let words = SaidWords {
            character,
            line: &answer.line,
            intent: occasion.intent,
            recent: &shown_recent,
            inventory: &inventory,
            present_ids: &present_ids,
            occasion: if occasion.declare {
                LineOccasion::Declaring
            } else if occasion.expect == Some(SayExpect::Attempt) {
                LineOccasion::Attempting
            } else if occasion.expect.is_some() {
                LineOccasion::Finishing
            } else {
                LineOccasion::Speaking
            },
        };
        let (mut effects, took) =
            judge_effects(app, route, &words, trade.as_ref(), &handles).await?;
        model_ms += took;
        // What the line says of a trade and what the books record agree, both ways
        // (`deal_mismatch`): a line that does not is worded once more with why; worded again and
        // still claiming what is not recorded it is refused, never shown, and one still not saying
        // a trade the books would settle settles nothing. Given words stand as said.
        let rewordable = occasion.given.is_none();
        if let Some(mismatch) = deal_mismatch(app, character, &effects, &present_ids, rewordable) {
            let reword = !deal_retried && rewordable;
            app.record_line(match mismatch {
                DealMismatch::Unrecorded(why) => format!(
                    "PERSONA deal_unsettled id={character} reason={why} reworded={}",
                    if reword { "yes" } else { "no" }
                ),
                DealMismatch::Unsaid => format!(
                    "PERSONA deal_unconfirmed id={character} reworded={}",
                    if reword { "yes" } else { "no" }
                ),
            });
            if reword {
                deal_retried = true;
                retry_reason = Some(mismatch.retry_reason());
                continue;
            }
            match mismatch {
                DealMismatch::Unrecorded(why) if rewordable => {
                    return Err(PersonaError::AnswerRefused {
                        replayed: false,
                        cause: LineError::Malformed {
                            detail: format!(
                                "the line still claims a trade that does not go through ({why})"
                            ),
                        }
                        .into(),
                    });
                }
                DealMismatch::Unrecorded(_) => {}
                DealMismatch::Unsaid => effects.deal = None,
            }
        }
        // A plain quote of the speaker's own wares is their stock price; a counter haggles.
        if !quote_retried
            && rewordable
            && !haggles(&effects)
            && let Some(why) = stock_misquote(app, character, &answer.quotes)
        {
            quote_retried = true;
            app.record_line(format!("PERSONA quote_reworded id={character}"));
            retry_reason = Some(why);
            continue;
        }
        break (answer, effects);
    };
    let said = settle(
        app,
        own,
        (&config, &by_state, &present_ids),
        (answer, effects, due_change),
        retry_reason,
    );
    let said = SaidLine {
        model_ms,
        total_ms: millis(started),
        ..said
    };
    crate::world::follow_judged(app, character, &said.inventory).await;
    app.record_line(format!(
        "PERSONA said id={character} model_ms={} total_ms={} leak_suspect={} retried={} gaps={} \
         fired={} dropped={} dropped_ids={} changes={}",
        said.model_ms,
        said.total_ms,
        said.leak_suspect,
        said.repeat_retried,
        said.gaps.len(),
        said.fired_triggers.len() + said.fired_emotional_triggers.len(),
        said.dropped.len(),
        logged_dropped(&said.dropped),
        said.inventory.len()
    ));
    Ok(said)
}
