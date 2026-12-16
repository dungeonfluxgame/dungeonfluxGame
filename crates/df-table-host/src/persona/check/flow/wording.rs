//! Line wording, narration cueing, reading duration estimates, and card hold pacing.

use std::sync::Arc;

use serde_json::{Value, json};

use df_playground::limits::MINIMUM_ROLL_HOLD_MS;
use df_rules::roll::{RollMode, RollRequest, RollResult, Skill};

use super::super::limits::{
    CARD_EXIT_MS, HEARD_OUT_BASE_MS, READ_CHARACTERS_PER_SECOND, RESULT_LEAD_MS,
};
use super::super::lines::{LineFacts, LineJob, LineMoment, ResultFacts, compose_line};
use super::super::numbers::{spoken_result, test_name};
use super::super::request::{
    CheckCall, CheckJudged, CheckRouteError, CheckRunRequest, LineVoice, ModeGround,
};
use super::super::routes::CheckRoutes;
use super::context::fallback_hero_display_name;
use super::pacer::{Pacer, failed};
use super::run::Drawn;
use crate::cast::routes::line_rest_ms;
use crate::persona::generate::load_persona;
use crate::persona::judge_route::judge_route;
use crate::persona::request::PersonaError;
use crate::persona::routes::{NarrateLine, Narrated, narrate_line};
use crate::speech::Voiced;
use crate::state::AppState;
use crate::text::TextRoute;

fn voice_of(narrated: &Narrated) -> LineVoice {
    match narrated.voice {
        Some(Voiced::Played { .. }) => LineVoice::Played,
        Some(Voiced::Failed { .. }) => LineVoice::Failed,
        None => LineVoice::TextOnly,
    }
}

/// `CHECK read_len moment=.. chars=.. est_s=..`: how long a line is and how long a voice takes to
/// read it at the owner's pace, so a station that runs long shows it.
pub(super) fn record_read_length(app: &AppState, moment: LineMoment, line: &str) {
    let characters = u64::try_from(line.chars().count()).unwrap_or(u64::MAX);
    let tenths = characters.saturating_mul(10) / READ_CHARACTERS_PER_SECOND;
    app.record_line(format!(
        "CHECK read_len moment={} chars={characters} est_s={}.{}",
        moment.key(),
        tenths / 10,
        tenths % 10
    ));
}

/// How long a spoken line takes to be heard out once it is cued.
pub(super) fn heard_out_ms(text: &str) -> u64 {
    line_rest_ms(HEARD_OUT_BASE_MS, text.chars().count())
}

/// The place, the situation, what is in sight and the character's action, as the line judges are
/// told them.
fn scene_facts(request: &CheckRunRequest) -> Value {
    let judge = &request.judge;
    let station = judge.station.as_ref();
    json!({
        "place": judge.place.as_deref().or_else(|| station.map(|station| station.setting.as_str())),
        "situation": station.map(|station| station.situation.as_str()),
        "in_sight": judge.in_sight,
        "action": judge.action,
        "already_told_aloud": request.told,
    })
}

pub(super) async fn cue(
    routes: &CheckRoutes,
    text: &str,
    speak: bool,
) -> Result<LineVoice, CheckRouteError> {
    let narrated = narrate_line(
        &routes.persona,
        &NarrateLine {
            text: text.to_owned(),
            speak,
        },
    )
    .await
    .map_err(failed)?;
    Ok(voice_of(&narrated))
}

pub(super) fn call_fields(call: &CheckCall) -> (&'static str, &'static str, String) {
    (
        call.kind.key(),
        call.skill.map_or("-", Skill::key),
        call.dc_band
            .map_or_else(|| "-".to_owned(), |band| band.value().to_string()),
    )
}

/// The two lines of a roll, worded while the first is not yet spoken.
pub(super) struct Lines {
    pub(super) called: String,
    pub(super) result: String,
}

/// What the lines are worded against: the route, the names to keep out and the call's facts,
/// which never depend on the dice.
pub(super) struct Wording {
    pub(super) route: Arc<TextRoute>,
    pub(super) names: Vec<String>,
    pub(super) called: LineFacts,
}

pub(super) async fn prepare_wording(
    routes: &CheckRoutes,
    request: &CheckRunRequest,
    judged: &CheckJudged,
    call: &CheckCall,
    rolled: &RollRequest,
) -> Result<Wording, CheckRouteError> {
    let persona = &routes.persona;
    let display_name = match load_persona(&persona.app, &request.judge.character).await {
        Ok(own) => own.display_name().to_owned(),
        Err(PersonaError::UnknownPersona { .. }) => {
            match fallback_hero_display_name(
                &persona.app,
                &request.judge.character,
                &request.judge.sheet,
            )
            .await
            {
                Some(name) => name,
                None => {
                    return Err(failed(PersonaError::UnknownPersona {
                        id: request.judge.character.clone(),
                    }));
                }
            }
        }
        Err(error) => return Err(failed(error)),
    };
    let route = judge_route(&persona.text, request.judge.model.as_deref())?;
    Ok(Wording {
        route,
        names: vec![display_name],
        called: call_facts(request, judged, call, rolled, LineMoment::Called, None),
    })
}

/// The facts a line of `call`'s roll `rolled` is worded from, at `moment`, with how it went once
/// the dice are drawn.
pub(super) fn call_facts(
    request: &CheckRunRequest,
    judged: &CheckJudged,
    call: &CheckCall,
    rolled: &RollRequest,
    moment: LineMoment,
    result: Option<ResultFacts>,
) -> LineFacts {
    LineFacts {
        moment,
        test: test_name(rolled),
        scene: scene_facts(request),
        initiator: judged.verdict.initiator,
        mode: call.mode,
        grounds: call.grounds,
        difficulty: call.dc_band.map(|band| band.difficulty_name()),
        result,
    }
}

/// The facts of the damage a hit dealt, read after the attack's result.
pub(super) fn damage_facts(
    request: &CheckRunRequest,
    judged: &CheckJudged,
    (rolled, result): &(RollRequest, RollResult),
) -> LineFacts {
    LineFacts {
        moment: LineMoment::Result,
        test: test_name(rolled),
        scene: scene_facts(request),
        initiator: judged.verdict.initiator,
        mode: RollMode::Normal,
        grounds: ModeGround::None,
        difficulty: None,
        result: Some(ResultFacts::of(result)),
    }
}

/// Words the result line of `drawn` (and a hit's damage line after it) with `job`, whose facts are
/// the result's; `damage` are the damage's facts.
pub(super) async fn word_result(
    routes: &CheckRoutes,
    job: LineJob<'_>,
    damage: Option<&LineFacts>,
    roll: &RollRequest,
    drawn: &Drawn,
) -> Result<(String, Option<String>), CheckRouteError> {
    let worded = compose_line(&job, spoken_result(roll, &drawn.result)).await?;
    routes.remember(worded.flourish());
    let damage_line = match (&drawn.damage, damage) {
        (Some((rolled, dealt)), Some(facts)) => {
            let said_with_result = routes.said_before();
            let damage_job = LineJob {
                facts,
                said_before: &said_with_result,
                ..job
            };
            let worded = compose_line(&damage_job, spoken_result(rolled, dealt)).await?;
            routes.remember(worded.flourish());
            Some(worded.text())
        }
        _ => None,
    };
    Ok((worded.text(), damage_line))
}

/// What the run does once the card is on screen: waits for the sum, reads the result, holds the
/// card until it has been heard out and two seconds more.
pub(super) struct Shown {
    pub(super) shown_ms: u64,
    pub(super) min_hold_ms: u64,
}

pub(super) async fn read_and_hold<P: Pacer>(
    routes: &CheckRoutes,
    pacer: &P,
    shown: &Shown,
    line: &str,
    speak: bool,
) -> Result<(LineVoice, u64, u64), CheckRouteError> {
    let app = &routes.persona.app;
    pacer.sleep_until_ms(shown.shown_ms + RESULT_LEAD_MS).await;
    let voice = cue(routes, line, speak).await?;
    let start_ms = pacer.elapsed_ms();
    let end_ms = start_ms + heard_out_ms(line);
    app.record_line(format!(
        "CHECK result_read start_ms={start_ms} end_ms={end_ms} voice={}",
        voice.key()
    ));
    pacer.sleep_until_ms(end_ms).await;
    let hold_ms = MINIMUM_ROLL_HOLD_MS.max(shown.min_hold_ms);
    pacer
        .sleep_until_ms(shown.shown_ms + RESULT_LEAD_MS + hold_ms + CARD_EXIT_MS)
        .await;
    Ok((voice, start_ms, end_ms))
}
