//! Emotion config loading, closed JSON schemas, and validated answer parsing for a persona line.

use serde::Deserialize;
use serde_json::{Value, json};

use df_content::persona::backfill::{Gap, check_gaps, gaps_schema};
use df_content::persona::privacy::split_leak_report;
use df_content::persona::{Appraisal, EmotionConfig, Persona};

use crate::persona::declare::{DeclaredAction, distinct};
use crate::persona::emotions::load_emotions;
use crate::persona::handles::Handles;
use crate::persona::request::{LineError, LineIdKind};
use crate::state::AppState;

use super::pricing::price_slot_miss;

/// The emotions and tones the answer may name: the campaign's list, or the built-in one (recorded)
/// when the file does not read, so a line is never stopped by it.
pub(in crate::persona) fn emotion_config(app: &AppState) -> EmotionConfig {
    load_emotions(app).unwrap_or_else(|error| {
        app.record_line(format!(
            "PERSONA state_unavailable id=emotions error={}",
            error.key()
        ));
        EmotionConfig::default()
    })
}

/// The tone ids the emotion list offers, each once.
fn tone_ids(config: &EmotionConfig) -> Vec<&str> {
    let mut tones: Vec<&str> = Vec::new();
    for definition in &config.emotions {
        if !tones.contains(&definition.tone.as_str()) {
            tones.push(&definition.tone);
        }
    }
    tones
}

fn id_list(description: &str) -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "description": description })
}

pub(in crate::persona) fn nullable(kind: &str, description: &str) -> Value {
    json!({ "type": [kind, "null"], "description": description })
}

/// The schema of the appraisal: its emotions and tone are the lists' ids.
fn appraisal_schema(config: &EmotionConfig) -> Value {
    let mut tones: Vec<Value> = tone_ids(config).into_iter().map(Value::from).collect();
    tones.push(Value::Null);
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["emotions", "toward", "rapport_delta", "attention", "tone"],
        "properties": {
            "emotions": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["emotion", "delta"],
                    "properties": {
                        "emotion": { "type": "string", "enum": config.ids() },
                        "delta": { "type": "integer" },
                    },
                },
            },
            "toward": nullable("string", "Id of the speaker it was toward, or null."),
            "rapport_delta": nullable("integer", "Change of their rapport, -100 to 100, or null."),
            "attention": {
                "type": "object",
                "additionalProperties": false,
                "required": ["focus", "topic", "noticed"],
                "properties": {
                    "focus": nullable("string", "Id of the speaker in focus, or null."),
                    "topic": nullable("string", "What they are focused on, a few words."),
                    "noticed": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["speaker", "gist"],
                            "properties": {
                                "speaker": { "type": "string" },
                                "gist": { "type": "string" },
                            },
                        },
                    },
                },
            },
            "tone": { "type": ["string", "null"], "enum": tones },
        },
    })
}

pub(super) fn line_schema(config: &EmotionConfig, behaviors: Vec<&str>) -> Value {
    let mut behavior_ids: Vec<Value> = behaviors.into_iter().map(Value::from).collect();
    behavior_ids.push(Value::Null);
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "line", "behavior", "fired_triggers", "fired_emotional_triggers", "revealed_secrets",
            "quotes", "gaps", "appraisal", "repeats_recent", "repeat_reason", "follows_intent",
            "intent_miss", "names_learned"
        ],
        "properties": {
            "line": { "type": "string", "description": "What the character says, one short line." },
            "behavior": {
                "type": ["string", "null"],
                "enum": behavior_ids,
                "description": "Id of the behavior the line takes, or null.",
            },
            "fired_triggers": id_list("Ids of the triggers the situation fires."),
            "fired_emotional_triggers": id_list("Ids of the emotional triggers it fires."),
            "revealed_secrets": id_list("Ids of the secrets the line gives away."),
            "quotes": {
                "type": "array",
                "description": "One entry per price or total the line states; empty when none.",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["item", "qty", "total_cp"],
                    "properties": {
                        "item": { "type": "string" },
                        "qty": { "type": "integer" },
                        "total_cp": { "type": "integer" },
                    },
                },
            },
            "gaps": gaps_schema(),
            "appraisal": appraisal_schema(config),
            "repeats_recent": { "type": "boolean" },
            "repeat_reason": nullable("string", "What of recent the line reuses, or null."),
            "follows_intent": { "type": "boolean" },
            "intent_miss": nullable("string", "How the line misses now.intent, or null."),
            "names_learned": id_list("Ids in others whose name the character now knows."),
        },
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct QuoteRecord {
    pub(super) item: String,
    pub(super) qty: u32,
    pub(super) total_cp: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LineRecord {
    line: String,
    behavior: Option<String>,
    fired_triggers: Vec<String>,
    fired_emotional_triggers: Vec<String>,
    revealed_secrets: Vec<String>,
    quotes: Vec<QuoteRecord>,
    gaps: Vec<Gap>,
    appraisal: Appraisal,
    repeats_recent: bool,
    repeat_reason: Option<String>,
    #[serde(default = "carried_out")]
    follows_intent: bool,
    #[serde(default)]
    intent_miss: Option<String>,
    #[serde(default)]
    names_learned: Vec<String>,
    #[serde(default)]
    declared_action: Option<DeclaredAction>,
}

/// An answer that does not say is taken to follow its intent (a line with no intent always does).
fn carried_out() -> bool {
    true
}

/// What the answer's ids are checked against.
pub(super) struct Lists<'a> {
    pub(super) config: &'a EmotionConfig,
    /// The characters present, by id: the cast other than the speaker, and the asker.
    pub(super) present: &'a [String],
}

/// A line answer whose ids were checked.
pub(super) struct Answer {
    pub(super) line: String,
    pub(super) behavior: Option<String>,
    pub(super) fired_triggers: Vec<String>,
    pub(super) fired_emotional: Vec<String>,
    pub(super) revealed_secrets: Vec<String>,
    pub(super) quotes: Vec<QuoteRecord>,
    pub(super) gaps: Vec<Gap>,
    pub(super) appraisal: Appraisal,
    pub(super) dropped: Vec<String>,
    /// What of `recent` the model says the line reuses.
    pub(super) repeat: Option<String>,
    /// How the model says the line misses its intent, when it does.
    pub(super) intent_miss: Option<String>,
    /// How the line's price slots do not fit its quotes, when they do not.
    pub(super) slot_miss: Option<String>,
    /// The characters present whose name the character learned with this line.
    pub(super) names_learned: Vec<String>,
    /// What the line declares the character is doing, for a declaration.
    pub(super) declared: Option<DeclaredAction>,
    pub(super) leak_suspect: bool,
}

/// That every id of `ids` is one of `known`.
fn check_ids<'a>(
    kind: LineIdKind,
    ids: &[String],
    known: impl Iterator<Item = &'a str> + Clone,
) -> Result<(), LineError> {
    match ids
        .iter()
        .find(|id| !known.clone().any(|known| known == id.as_str()))
    {
        Some(id) => Err(LineError::UnknownId {
            kind,
            id: id.clone(),
        }),
        None => Ok(()),
    }
}

/// `appraisal` with only what is valid: an emotion not on the list, a speaker who is not present
/// and a tone not offered are dropped and named in the second part as `kind:id`; a change is held
/// within -100 to 100.
fn check_appraisal(mut appraisal: Appraisal, lists: &Lists<'_>) -> (Appraisal, Vec<String>) {
    let mut dropped = Vec::new();
    let present = |id: &str| lists.present.iter().any(|seen| seen == id);
    appraisal.emotions.retain_mut(|change| {
        let known = lists.config.knows(&change.emotion);
        if known {
            change.delta = change.delta.clamp(-100, 100);
        } else {
            dropped.push(format!("emotion:{}", change.emotion));
        }
        known
    });
    if let Some(toward) = appraisal.toward.take_if(|toward| !present(toward)) {
        dropped.push(format!("toward:{toward}"));
        appraisal.rapport_delta = None;
    }
    if let Some(focus) = appraisal.attention.focus.take_if(|focus| !present(focus)) {
        dropped.push(format!("focus:{focus}"));
    }
    appraisal.attention.noticed.retain(|line| {
        let seen = present(&line.speaker);
        if !seen {
            dropped.push(format!("speaker:{}", line.speaker));
        }
        seen
    });
    let tones = tone_ids(lists.config);
    if let Some(tone) = appraisal
        .tone
        .take_if(|tone| !tones.contains(&tone.as_str()))
    {
        dropped.push(format!("tone:{tone}"));
    }
    (appraisal, dropped)
}

/// The line `answer` gives for `own`, whose behaviors, triggers and secrets it may name. The
/// answer also reports whether the line gives away the private side: the model's judgement.
pub(super) fn read_line(
    answer: &Value,
    own: &Persona,
    lists: &Lists<'_>,
) -> Result<Answer, LineError> {
    let (answer, report) = split_leak_report(answer).map_err(|error| LineError::Malformed {
        detail: error.to_string(),
    })?;
    let mut record = LineRecord::deserialize(&answer).map_err(|error| LineError::Malformed {
        detail: error.to_string(),
    })?;
    let line = record.line.trim();
    if line.is_empty() {
        return Err(LineError::Blank);
    }
    // An unknown behavior or trigger id is dropped and reported; the line is still said.
    let mut dropped = Vec::new();
    let behaviors = own.private_behaviors();
    if let Some(id) = record
        .behavior
        .take_if(|id| !behaviors.iter().any(|item| item.id == *id))
    {
        dropped.push(format!("behavior:{id}"));
    }
    let triggers = own.private_triggers();
    record.fired_triggers.retain(|id| {
        let known = triggers.iter().any(|item| item.id == *id);
        if !known {
            dropped.push(format!("trigger:{id}"));
        }
        known
    });
    let emotional = own.emotional_triggers();
    record.fired_emotional_triggers.retain(|id| {
        let known = emotional.iter().any(|item| item.id == *id);
        if !known {
            dropped.push(format!("trigger:{id}"));
        }
        known
    });
    check_ids(
        LineIdKind::Secret,
        &record.revealed_secrets,
        own.private_secrets().iter().map(|item| item.id.as_str()),
    )?;
    check_gaps(&record.gaps).map_err(|error| LineError::Gaps { cause: error })?;
    let (appraisal, dropped_appraisal) = check_appraisal(record.appraisal, lists);
    dropped.extend(dropped_appraisal);
    record.names_learned.retain(|id| {
        let present = lists.present.iter().any(|seen| seen == id);
        if !present {
            dropped.push(format!("name:{id}"));
        }
        present
    });
    let repeat = record.repeats_recent.then(|| {
        record
            .repeat_reason
            .filter(|reason| !reason.trim().is_empty())
            .unwrap_or_else(|| "the line reuses a phrase or shape of recent".to_owned())
    });
    let intent_miss = (!record.follows_intent).then(|| {
        record
            .intent_miss
            .filter(|reason| !reason.trim().is_empty())
            .unwrap_or_else(|| "the line does not carry out the intent".to_owned())
    });
    let slot_miss = price_slot_miss(line, record.quotes.len());
    Ok(Answer {
        line: line.to_owned(),
        behavior: record.behavior,
        fired_triggers: record.fired_triggers,
        fired_emotional: record.fired_emotional_triggers,
        revealed_secrets: record.revealed_secrets,
        quotes: record.quotes,
        gaps: record.gaps,
        appraisal,
        dropped,
        repeat,
        intent_miss,
        slot_miss,
        names_learned: record.names_learned,
        declared: record.declared_action.map(|action| DeclaredAction {
            items_in_use: distinct(action.items_in_use),
            ..action
        }),
        leak_suspect: report.leaks,
    })
}

/// `answer` with the handles it named (whom it is toward, attends to, noticed, learned the name
/// of) read back to ids; it was checked against the handles the character was shown.
pub(super) fn with_ids(mut answer: Answer, handles: &Handles) -> Answer {
    answer.appraisal = handles.appraisal_ids(answer.appraisal);
    answer.names_learned = answer
        .names_learned
        .iter()
        .filter_map(|called| handles.id_of(called))
        .collect();
    answer
}
