//! Async story judges (bounded retry loop, pace judge, knowledge judge, revealable judge) and
//! story-state persistence for struck, served, and revealable judgements.

use std::time::Instant;

use serde_json::{Value, json};

use df_content::persona::PersonaSecret;

use crate::blocking::run_blocking;
use crate::persona::reveal::verdicts_schema;
use crate::persona::story::{
    HeldSecret, Question, Revealable, Story, StoryError, StoryRouteError, StoryRoutes, ask_once,
    read_story, story_path, write_story,
};
use crate::persona::story_clues::Findings;
use crate::text::TextRoute;

use super::prompts::{KNOWLEDGE_INSTRUCTION, REVEALABLE_INSTRUCTION, SERVED_INSTRUCTION};
use super::rules::{
    gave_up_line, party_found, read_knowledge, read_revealable, read_served, still_judged,
};
use super::turn::Turn;
use super::types::{Departure, JUDGE_ATTEMPTS, KNOWLEDGE_UNREAD, PLAYER, Pace};

/// Whether play at `place` has given what its beat offers, and whether its danger has struck, by
/// `said`, as the pace judge reads it. At the story's last place being served is its end: the
/// truth behind the hook has come out (run 94: talk going round there would have ended the story
/// before the truth was found). A choice still open is made by going on (run 108: the inn waited
/// thirty lines for the players to decide).
pub(super) async fn place_served(
    route: &TextRoute,
    asked: &Story,
    (place, present, findings): (&str, &[String], &Findings),
    (said_before, said_here): (&[String], &[String]),
) -> Result<Pace, StoryRouteError> {
    let beat = asked.beats.iter().find(|beat| beat.scene == place);
    let danger = asked
        .scenes
        .iter()
        .find(|scene| scene.id == place)
        .map(|scene| &scene.danger);
    let held: Vec<&str> = asked
        .characters
        .iter()
        .filter(|character| present.contains(&character.id))
        .flat_map(|character| character.secrets.iter().map(|secret| secret.text.as_str()))
        .collect();
    let question = Question {
        operation: "story_served",
        instruction: SERVED_INSTRUCTION,
        schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["why", "served", "struck"],
            "properties": {
                "why": {"type": "string"},
                "served": {"type": "boolean"},
                "struck": {"type": "boolean"}
            }
        }),
    };
    let last_place = asked.scenes.last().is_some_and(|scene| scene.id == place);
    // What is on show here and how far play has got with it (seen, worked out).
    let clues: Vec<Value> = beat
        .map(|beat| beat.exhibits.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|id| asked.evidence.iter().find(|piece| &piece.id == id))
        .map(|piece| {
            json!({
                "up_close": piece.up_close, "seen": findings.is_seen(&piece.id),
                "worked_out": findings.is_worked_out(&piece.id)
            })
        })
        .collect();
    let facts = json!({
        "hook": asked.hook, "last_place": last_place,
        "beat": beat.map(|beat| json!({"happens": beat.happens, "turns_on": beat.turns_on})),
        "danger": danger, "held": held, "said_before": said_before, "said_here": said_here,
        "on_show": clues
    });
    // No reading: the place is not judged served and its danger not struck; play stays, and
    // the next move asks again.
    let unread = Pace {
        served: false,
        struck: false,
    };
    Ok(judge(route, &question, facts, read_served)
        .await?
        .unwrap_or(unread))
}

/// Asks a judge's `question`, at most [`JUDGE_ATTEMPTS`] times: an answer its reader refuses is
/// asked again (each is a `TEXT rejected` line) with every reason so far in the facts
/// (`previous_refusal`), so no question is asked twice as it was. `None` when no answer read,
/// after one `PERSONA judge_gave_up operation= after=` line: each caller then takes its own
/// stated outcome, never the end of play (run 95: a refusal with no detail stopped the story at
/// its first move).
// TODO(DEV-12): a test of each judge's outcome when it gives no reading (pace, stage, clues,
// which thing, hidden, revealable); the knowledge and names judges' are tested.
pub(in crate::persona) async fn judge<T>(
    route: &TextRoute,
    question: &Question,
    mut facts: Value,
    read: impl Fn(&Value) -> Result<T, StoryError>,
) -> Result<Option<T>, StoryRouteError> {
    let mut refusals: Vec<String> = Vec::new();
    for _ in 0..JUDGE_ATTEMPTS {
        match ask_once(route, question, facts.clone(), &read).await? {
            Ok(value) => return Ok(Some(value)),
            Err(cause) => {
                let cause = cause.to_string();
                if !refusals.contains(&cause) {
                    refusals.push(cause);
                }
                facts["previous_refusal"] = json!(refusals.join("; "));
            }
        }
    }
    route.record_line(gave_up_line(question.operation));
    Ok(None)
}

/// Why `goal` is not one its speaker can carry out, by `knows`, as the knowledge judge reads it:
/// it holds what they could not know, sends them to themself, repeats what was already asked or
/// done (run 94: four players in turn followed the same wheel ruts), or, by `departure`, keeps
/// them at a place they leave or sends them off one they stay at. `None` when none of these. A
/// goal the judge gave no reading of is refused too ([`KNOWLEDGE_UNREAD`]).
pub(super) async fn beyond_knowledge(
    route: &TextRoute,
    goal: &str,
    knows: Value,
    departure: Departure<'_>,
) -> Result<Option<String>, StoryRouteError> {
    let question = Question {
        operation: "story_knowledge",
        instruction: KNOWLEDGE_INSTRUCTION,
        schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["beyond", "to_self", "repeats", "sets_off", "detail"],
            "properties": {
                "beyond": {"type": "boolean"},
                "to_self": {"type": "boolean"},
                "repeats": {"type": "boolean"},
                "sets_off": {"type": "boolean"},
                "detail": {"type": ["string", "null"]}
            }
        }),
    };
    let read = |answer: &Value| read_knowledge(answer, departure);
    let facts = json!({"goal": goal, "knows": knows, "going_to": departure.going_to()});
    Ok(judge(route, &question, facts, read)
        .await?
        .unwrap_or_else(|| Some(KNOWLEDGE_UNREAD.to_owned())))
}

/// Keeps in the stored story that the danger has struck at `place`.
pub(super) async fn keep_struck(routes: &StoryRoutes, place: &str) -> Result<(), StoryRouteError> {
    keep_judged(routes, place, |story| &mut story.struck).await
}

/// Keeps in the stored story that `place` has given what it offers, at a table whose players
/// are seated: its way on stays open until a player sets off.
pub(super) async fn keep_served(routes: &StoryRoutes, place: &str) -> Result<(), StoryRouteError> {
    keep_judged(routes, place, |story| &mut story.served).await?;
    routes
        .app
        .record_line(format!("PERSONA story_served place={place} way_on=open"));
    Ok(())
}

/// Adds `place` to the list of the stored story `kept` picks, once.
async fn keep_judged(
    routes: &StoryRoutes,
    place: &str,
    kept: fn(&mut Story) -> &mut Vec<String>,
) -> Result<(), StoryRouteError> {
    let bad = |cause| StoryRouteError::BadRequest { cause };
    let _writing = routes.story_write.lock().await;
    let (path, place) = (story_path(&routes.app), place.to_owned());
    run_blocking(
        move || {
            let mut story = read_story(&path).map_err(bad)?;
            let places = kept(&mut story);
            if !places.contains(&place) {
                places.push(place);
                write_story(&path, &story).map_err(bad)?;
            }
            Ok(())
        },
        StoryRouteError::Stopped,
    )
    .await
}

/// The secrets of those here and no player that play has made revealable at the place where the
/// danger struck: the kept judgement while the findings are those it was made on, else the
/// revealable judge's, joined to the one kept there (a secret once revealable stays so) and kept.
pub(super) async fn revealable_secrets(
    turn: &Turn<'_>,
) -> Result<Vec<HeldSecret>, StoryRouteError> {
    let (view, place) = (turn.view, &turn.request.place);
    let stored = &view.stored;
    let found = stored.findings.seen.len() + stored.findings.worked_out.len();
    if let Some(judged) = still_judged(stored.revealable.as_ref(), place, found) {
        return Ok(judged.to_vec());
    }
    let held: Vec<(&str, &PersonaSecret)> = stored
        .characters
        .iter()
        .filter(|character| character.part != PLAYER)
        .filter(|character| view.present.contains(&view.handles.shown(&character.id)))
        .flat_map(|character| {
            let holder = character.id.as_str();
            character.secrets.iter().map(move |secret| (holder, secret))
        })
        .collect();
    let mut ids: Vec<&str> = Vec::new();
    for (_, secret) in &held {
        if !ids.contains(&secret.id.as_str()) {
            ids.push(&secret.id);
        }
    }
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let secrets: Vec<Value> = held
        .iter()
        .map(|(_, secret)| {
            json!({
                "id": secret.id, "text": secret.text,
                "reveal_conditions": secret.reveal_conditions
            })
        })
        .collect();
    let facts = json!({
        "secrets": secrets, "party_found": party_found(stored, true), "said": turn.recent
    });
    let question = Question {
        operation: "story_revealable",
        instruction: REVEALABLE_INSTRUCTION,
        schema: verdicts_schema(&ids),
    };
    let started = Instant::now();
    // No reading: nothing more is revealable yet; the next move judges again.
    let holds = judge(turn.route, &question, facts, |answer: &Value| {
        read_revealable(answer, &ids)
    })
    .await?
    .unwrap_or_default();
    let mut revealable: Vec<HeldSecret> = stored
        .revealable
        .iter()
        .filter(|kept| kept.place == *place)
        .flat_map(|kept| kept.secrets.iter().cloned())
        .collect();
    for (holder, secret) in held {
        let judged = HeldSecret {
            holder: holder.to_owned(),
            secret: secret.id.clone(),
        };
        if holds.contains(&secret.id) && !revealable.contains(&judged) {
            revealable.push(judged);
        }
    }
    let kept = Revealable {
        place: place.clone(),
        findings: found,
        secrets: revealable.clone(),
    };
    keep_revealable(turn.routes, kept).await?;
    turn.routes.app.record_line(format!(
        "PERSONA story_revealable place={place} secrets={} revealable={} duration_ms={}",
        ids.len(),
        revealable.len(),
        started.elapsed().as_millis()
    ));
    Ok(revealable)
}

/// Keeps in the stored story the revealable judgement `judged`.
async fn keep_revealable(routes: &StoryRoutes, judged: Revealable) -> Result<(), StoryRouteError> {
    let bad = |cause| StoryRouteError::BadRequest { cause };
    let _writing = routes.story_write.lock().await;
    let path = story_path(&routes.app);
    run_blocking(
        move || {
            let mut story = read_story(&path).map_err(bad)?;
            story.revealable = Some(judged);
            write_story(&path, &story).map_err(bad)
        },
        StoryRouteError::Stopped,
    )
    .await
}
