//! Frame judgement execution: short-circuiting focus/declare/untriggerable requests and running
//! the model call with length and validation retries.

use std::sync::Arc;
use std::time::Instant;

use serde_json::{Value, json};

use crate::persona::generate::text_request;
use crate::persona::judge_route::{ask_request, judge_route};
use crate::persona::perceive;
use crate::state::AppState;
use crate::text::TextRuntime;

use super::config::{DECLARED_SHOT, frames_path, read_frames};
use super::schema::{
    COUNT_INSTRUCTION, FRAME_INSTRUCTION, OUTPUT_NAME, frame_facts, frame_schema, inventory_facts,
    items_in_view, keeper_accounts, parse_frame, speaker_inventories, within_target,
};
use super::types::{
    FrameAsk, FrameError, FrameJudgement, FrameRequest, FrameRouteError, bad, malformed,
};

/// What the route works with: the host and the text surface the question goes to.
pub(super) struct FrameRoutes {
    pub(super) app: Arc<AppState>,
    pub(super) text: Arc<TextRuntime>,
}

/// Judges `request` against the settings read now, and records the answer.
pub(super) async fn judge(
    routes: &FrameRoutes,
    request: &FrameRequest,
) -> Result<FrameJudgement, FrameRouteError> {
    if request.picture.trim().is_empty() {
        return Err(bad(FrameError::EmptyPicture));
    }
    match &request.ask {
        FrameAsk::Line {} if request.lines.is_empty() => return Err(bad(FrameError::NoLines)),
        FrameAsk::Focus { look } if look.trim().is_empty() => {
            return Err(bad(FrameError::EmptyFocus));
        }
        FrameAsk::Declare { scene } if scene.trim().is_empty() => {
            return Err(bad(FrameError::EmptyDeclare));
        }
        _ => {}
    }
    let path = frames_path(&routes.app);
    let app = Arc::clone(&routes.app);
    let (config, items) = crate::blocking::run_blocking(
        move || {
            let config = read_frames(&path).map_err(bad)?;
            Ok((config, crate::world::place_items(&app)))
        },
        FrameRouteError::Stopped,
    )
    .await?;
    if let Some(chosen) = request
        .chosen_item
        .as_ref()
        .filter(|chosen| !items.iter().any(|offered| offered.id == **chosen))
    {
        return Err(bad(FrameError::UnknownItem { id: chosen.clone() }));
    }
    let keepers = keeper_accounts(&routes.app, &items).await;
    let gate_percent = request.gate_percent.unwrap_or(config.gate_percent);
    if gate_percent > 100 {
        return Err(bad(FrameError::InvalidGate { gate_percent }));
    }
    // A close look at an item or a found clue cuts to its own shot at once.
    let inspect_shot = config
        .inspect_shot
        .as_ref()
        .and_then(|id| config.shots.iter().find(|shot| shot.id == *id));
    if let FrameAsk::Focus { look } = &request.ask {
        let shot = inspect_shot.ok_or_else(|| bad(FrameError::NoInspectShot))?;
        routes.app.record_line(format!(
            "PERSONA frame_judged changed_percent=0 gate={gate_percent} triggered=true changes=0 \
             shot={} offered=0 inspected=- chosen=- inspection=true reason=focus duration_ms=0",
            shot.id
        ));
        return Ok(FrameJudgement {
            changed_percent: 0,
            since_percent: request.peak_percent.min(100),
            changes: Vec::new(),
            next_picture: look.trim().to_owned(),
            shot: shot.id.clone(),
            shot_look: shot.look.clone(),
            gate_percent,
            triggered: true,
            inspecting: None,
            inspection: true,
            edit_rule: config.edit_rule,
            show: config.show,
            ask: request.ask.clone(),
            items_in_view: Vec::new(),
            pieces_shown: None,
        });
    }
    if let FrameAsk::Declare { scene } = &request.ask {
        routes.app.record_line(format!(
            "PERSONA frame_judged changed_percent=0 gate={gate_percent} triggered=true changes=0 \
             shot=declared offered=0 inspected=- chosen=- inspection=false reason=declared \
             duration_ms=0"
        ));
        return Ok(FrameJudgement {
            changed_percent: 0,
            since_percent: request.peak_percent.min(100),
            changes: Vec::new(),
            next_picture: scene.trim().to_owned(),
            shot: DECLARED_SHOT.to_owned(),
            shot_look: config.show.declare_framing.clone(),
            gate_percent,
            triggered: true,
            inspecting: None,
            inspection: false,
            edit_rule: config.edit_rule,
            show: config.show,
            ask: request.ask.clone(),
            items_in_view: Vec::new(),
            pieces_shown: None,
        });
    }
    // No change passes a gate of 100, so the lines start a frame only as a new inspection; with
    // nothing to inspect the judgement could start none, and no model is asked for it.
    let cannot_start = request.ask == (FrameAsk::Line {})
        && request.count.is_none()
        && gate_percent == 100
        && (items.is_empty() || inspect_shot.is_none());
    // The settings hold a shot besides the inspection's (`FrameConfig::validate`).
    let stays = config
        .judged_shots()
        .next()
        .filter(|_| cannot_start)
        .map(|shot| (shot.id.clone(), shot.look.clone()));
    if let Some((shot, shot_look)) = stays {
        routes.app.record_line(format!(
            "PERSONA frame_not_judged reason=line gate={gate_percent} offered={} \
             cause=cannot_start",
            items.len()
        ));
        return Ok(FrameJudgement {
            changed_percent: 0,
            since_percent: request.peak_percent.min(100),
            changes: Vec::new(),
            next_picture: request.picture.trim().to_owned(),
            shot,
            shot_look,
            gate_percent,
            triggered: false,
            inspecting: None,
            inspection: false,
            edit_rule: config.edit_rule,
            show: config.show,
            ask: request.ask.clone(),
            items_in_view: Vec::new(),
            pieces_shown: None,
        });
    }
    let route = judge_route(&routes.text, request.model.as_deref())?;
    let inventories = speaker_inventories(&routes.app, &request.speakers);
    let mut facts = frame_facts(request, &items, &keepers, &config);
    facts["inventory"] = inventory_facts(&inventories);
    facts["attending"] = perceive::attending(&routes.app, &request.speakers, &items).await?;
    let mut schema = frame_schema(&request.speakers, &items, &inventories, &config);
    // A chosen item is the only one the judge may name as looked at closely.
    if let Some(chosen) = &request.chosen_item {
        schema["properties"]["inspected_item"]["enum"] = json!([chosen, null]);
    }
    // A count is of the picture itself, which the judge is given to look at.
    let counted = match &request.count {
        Some(count) => {
            let media = crate::media_library::media_directory(routes.app.playground().files());
            let picture = count.picture.clone();
            let image = crate::blocking::run_blocking(
                move || Ok::<_, ()>(perceive::read_image(&media, &picture, true)),
                (),
            )
            .await
            .ok()
            .flatten()
            .flatten()
            .ok_or_else(|| {
                bad(FrameError::UnknownItem {
                    id: count.picture.clone(),
                })
            })?;
            facts["count"] = json!({ "what": count.what });
            schema["properties"]["pieces_shown"] = json!({ "type": "integer" });
            if let Some(required) = schema["required"].as_array_mut() {
                required.push(json!("pieces_shown"));
            }
            Some(image)
        }
        None => None,
    };
    let instruction = if counted.is_some() {
        format!("{FRAME_INSTRUCTION} {COUNT_INSTRUCTION}")
    } else {
        FRAME_INSTRUCTION.to_owned()
    };
    let started = Instant::now();
    // A picture over its target is asked again with every reason so far until one fits, never cut
    // short: a longer one is refused by the image backend (Forge takes 4000 characters in all).
    // Any other refused answer is asked again once with its reason, as the other judges do.
    let mut refusals: Vec<String> = Vec::new();
    let mut asked_again = false;
    let parsed = loop {
        let mut question = text_request(
            route.profile(),
            &instruction,
            facts.clone(),
            OUTPUT_NAME,
            schema.clone(),
        );
        if let Some((media_type, bytes)) = &counted {
            question.images = vec![df_ai::text::TextImage {
                label: "Counted picture".to_owned(),
                media_type: *media_type,
                bytes: bytes.clone(),
            }];
        }
        let read = |answer: &Value| {
            let parsed = parse_frame(answer, &request.speakers, &items, &config)
                .and_then(|parsed| within_target(parsed, request.picture_target_characters))?;
            let pieces = match counted {
                Some(_) => Some(
                    answer["pieces_shown"]
                        .as_u64()
                        .ok_or_else(|| malformed("'pieces_shown' is not a count"))?,
                ),
                None => None,
            };
            Ok((parsed, items_in_view(answer, &inventories)?, pieces))
        };
        match ask_request(&route, "frame", &question, read).await {
            Err(FrameRouteError::AnswerRefused {
                cause:
                    cause @ FrameError::PictureOverTarget {
                        characters,
                        target_characters,
                    },
                ..
            }) => {
                routes.app.record_line(format!(
                    "PERSONA frame_retried reason=picture_over_target characters={characters} \
                     target={target_characters}"
                ));
                refusals.push(cause.to_string());
                facts["previous_refusal"] = json!(refusals.join("; "));
            }
            Err(FrameRouteError::AnswerRefused { cause, .. }) if !asked_again => {
                routes.app.record_line(format!(
                    "PERSONA frame_retried reason={} detail={cause}",
                    cause.key()
                ));
                asked_again = true;
                refusals.push(cause.to_string());
                facts["previous_refusal"] = json!(refusals.join("; "));
            }
            asked => {
                if let Err(FrameRouteError::AnswerRefused { cause, .. }) = &asked {
                    routes.app.record_line(format!(
                        "PERSONA frame_refused reason={} detail={cause}",
                        cause.key()
                    ));
                }
                break asked?;
            }
        }
    };
    let (parsed, items_in_view, pieces_shown) = parsed;
    if let (Some(count), Some(pieces)) = (&request.count, pieces_shown) {
        routes.app.record_line(format!(
            "PERSONA frame_counted picture={} pieces_shown={pieces}",
            count.picture
        ));
    }
    let since_percent = parsed.changed_percent.max(request.peak_percent.min(100));
    let inspection = inspect_shot.is_some()
        && parsed.inspected.is_some()
        && parsed.begins_look(request.last_inspected.as_deref());
    let shot = match inspect_shot {
        Some(shot) if inspection => shot.clone(),
        _ => parsed.shot,
    };
    let triggered =
        inspection || request.ask == FrameAsk::Schedule {} || since_percent > gate_percent;
    routes.app.record_line(format!(
        "PERSONA frame_judged changed_percent={} gate={gate_percent} triggered={triggered} \
         changes={} shot={} offered={} inspected={} chosen={} inspection={inspection} reason={} \
         duration_ms={}",
        parsed.changed_percent,
        parsed.changes.len(),
        shot.id,
        items.len(),
        parsed
            .inspected
            .as_ref()
            .map_or("-", |offered| offered.id.as_str()),
        request.chosen_item.as_deref().unwrap_or("-"),
        request.ask.reason().key(),
        started.elapsed().as_millis()
    ));
    Ok(FrameJudgement {
        changed_percent: parsed.changed_percent,
        since_percent,
        changes: parsed.changes,
        next_picture: parsed.next_picture,
        shot: shot.id,
        shot_look: shot.look,
        gate_percent,
        triggered,
        inspecting: parsed.inspected,
        inspection,
        edit_rule: config.edit_rule,
        show: config.show,
        ask: request.ask.clone(),
        items_in_view,
        pieces_shown,
    })
}
