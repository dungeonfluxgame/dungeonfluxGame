//! Axum handlers and router for `/dev/persona/frame`, `/timing`, `/schedule`, and `/every`.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::response::Response;
use axum::routing::{get, post};

use df_playground::controls::{FrameMoment, FrameReason, PlateFrame};
use df_playground::media::is_plain_file_name;

use crate::blocking::run_owned;
use crate::dev_http::{parse_body, reply};
use crate::state::AppState;
use crate::text::TextRuntime;

use super::config::default_every_seconds;
use super::judge::{FrameRoutes, judge};
use super::types::{
    FrameError, FrameEveryRequest, FrameEveryState, FrameRequest, FrameRouteError,
    FrameScheduleRequest, FrameTimed, FrameTimingRequest, PERSONA_FRAME, PERSONA_FRAME_EVERY,
    PERSONA_FRAME_SCHEDULE, PERSONA_FRAME_TIMING, bad,
};

/// Records one moment of a frame the watch makes as a `PERSONA frame_timing` line, stamped on the
/// playground's clock.
async fn timing(State(routes): State<Arc<FrameRoutes>>, bytes: Bytes) -> Response {
    let result = match parse_body::<FrameTimingRequest>(&bytes) {
        Ok(request) if !is_plain_file_name(&request.frame) => {
            Err(bad(FrameError::InvalidFrameName {
                name: request.frame,
            }))
        }
        Ok(request) => {
            let playground = routes.app.playground();
            let at_ms = playground.clock_ms();
            // A scheduled frame's start says when it was due, so a late one shows in the log.
            let mut due = String::new();
            playground.change_plate(|plate, _| {
                if request.moment == FrameMoment::Started && request.reason == FrameReason::Schedule
                {
                    due = format!(
                        " due_at_ms={}",
                        plate
                            .due_at_ms
                            .map_or_else(|| "-".to_owned(), |due| due.to_string())
                    );
                }
                // Every frame that starts is in flight until its one closing moment, so frames made
                // together count together and one's end never clears another's.
                match request.moment {
                    FrameMoment::Started => {
                        if !plate.in_flight.contains(&request.frame) {
                            plate.in_flight.push(request.frame.clone());
                        }
                    }
                    FrameMoment::Shown | FrameMoment::Failed | FrameMoment::Dropped => {
                        plate.in_flight.retain(|frame| *frame != request.frame);
                    }
                    FrameMoment::Ended => {}
                }
                plate.making = !plate.in_flight.is_empty();
                if let (FrameMoment::Dropped, Some(why)) = (request.moment, request.dropped) {
                    due.push_str(&format!(" why={}", why.key()));
                }
                // How long the room plate before this one was up, against the schedule's interval.
                if request.moment == FrameMoment::Shown && !request.reason.is_insert() {
                    if let Some(before) = plate.room_shown_ms {
                        let gap_ms = at_ms.saturating_sub(before);
                        due.push_str(&format!(" gap_ms={gap_ms}"));
                        if plate.every_ms > 0 && gap_ms > plate.every_ms {
                            due.push_str(&format!(" late_ms={}", gap_ms - plate.every_ms));
                        }
                    }
                    plate.room_shown_ms = Some(at_ms);
                }
                plate.last = Some(PlateFrame {
                    frame: request.frame.clone(),
                    reason: request.reason,
                    moment: request.moment,
                    at_ms,
                });
            });
            routes.app.record_line(format!(
                "PERSONA frame_timing moment={} frame={} reason={} at_ms={at_ms} took_ms={}{due}",
                request.moment.key(),
                request.frame,
                request.reason.key(),
                request.took_ms
            ));
            if let Some(declared) = &request.declared {
                // A refused plate says how many people it showed against the cast, and that it was
                // never shown; a shown one when it went up.
                let outcome = match &declared.rejected {
                    Some(rejected) => format!(
                        "rejected=extra_figures people={} cast={} failed_at_ms={at_ms}",
                        rejected.people, rejected.cast
                    ),
                    None => format!("shown_at_ms={at_ms}"),
                };
                routes.app.record_line(format!(
                    "PERSONA declared who={} plate={} superseded={} queue_wait_ms={} \
                     made_ms={} first_made_ms={} attempt={} base={} reason={} {outcome}",
                    declared.who,
                    request.frame,
                    declared.superseded,
                    declared.queue_wait_ms,
                    declared.made_ms,
                    declared
                        .first_made_ms
                        .map_or_else(|| "-".to_owned(), |ms| ms.to_string()),
                    declared.attempt,
                    declared.base,
                    declared.reason
                ));
            }
            if let Some(revealed) = &request.revealed {
                let picture = if is_plain_file_name(&revealed.picture) {
                    revealed.picture.as_str()
                } else {
                    "-"
                };
                if request.moment == FrameMoment::Started && revealed.behind > 0 {
                    routes.app.record_line(format!(
                        "PERSONA reveal_queued picture={picture} behind={}",
                        revealed.behind
                    ));
                }
                match revealed.refused {
                    Some(refusal) => routes.app.record_line(format!(
                        "PERSONA refused verb=reveal picture={picture} error={}",
                        refusal.key()
                    )),
                    None if request.moment == FrameMoment::Shown => {
                        routes.app.record_line(format!(
                            "PERSONA revealed picture={picture} hold_ms={}",
                            revealed.hold_ms
                        ));
                    }
                    None => {}
                }
            }
            routes.app.announce_change();
            Ok(FrameTimed { at_ms })
        }
        Err(error) => Err(FrameRouteError::InvalidBody(error)),
    };
    if let Err(error) = &result {
        routes.app.record_line(format!(
            "PERSONA refused verb=frame_timing error={}",
            error.key()
        ));
    }
    reply(result)
}

/// Takes the frame watch's schedule into the plate timer the toolbar shows, with one
/// `PERSONA frame_schedule running=.. every_ms=.. due_at_ms=<playground clock|->` line when it
/// changed.
async fn schedule(State(routes): State<Arc<FrameRoutes>>, bytes: Bytes) -> Response {
    let result = match parse_body::<FrameScheduleRequest>(&bytes) {
        Ok(request) => {
            let playground = routes.app.playground();
            let mut due_at_ms = None;
            let changed = playground.change_plate(|plate, now_ms| {
                due_at_ms = request
                    .due_in_ms
                    .filter(|_| request.running)
                    .map(|due_in| now_ms.saturating_add(due_in));
                plate.running = request.running;
                plate.every_ms = request.every_ms;
                plate.due_at_ms = due_at_ms;
                plate.missed = request.missed;
                if !request.running {
                    plate.making = false;
                    plate.in_flight.clear();
                }
            });
            if changed {
                routes.app.record_line(format!(
                    "PERSONA frame_schedule running={} every_ms={} due_at_ms={} missed={}",
                    request.running,
                    request.every_ms,
                    due_at_ms.map_or_else(|| "-".to_owned(), |due| due.to_string()),
                    request.missed
                ));
                routes.app.announce_change();
            }
            Ok(FrameTimed {
                at_ms: playground.clock_ms(),
            })
        }
        Err(error) => Err(FrameRouteError::InvalidBody(error)),
    };
    if let Err(error) = &result {
        routes.app.record_line(format!(
            "PERSONA refused verb=frame_schedule error={}",
            error.key()
        ));
    }
    reply(result)
}

async fn frame(State(routes): State<Arc<FrameRoutes>>, bytes: Bytes) -> Response {
    let result = match parse_body::<FrameRequest>(&bytes) {
        Ok(request) => {
            let owned = Arc::clone(&routes);
            run_owned(
                async move { judge(&owned, &request).await },
                FrameRouteError::Stopped,
            )
            .await
        }
        Err(error) => Err(FrameRouteError::InvalidBody(error)),
    };
    if let Err(error) = &result {
        routes
            .app
            .record_line(format!("PERSONA refused verb=frame error={}", error.key()));
    }
    reply(result)
}

fn frame_every_state(app: &AppState) -> FrameEveryState {
    let playground = app.playground();
    let plate = playground.snapshot().controls.plate;
    let override_every_ms = playground.plate_every_override_ms();
    let effective_every_ms = override_every_ms.unwrap_or(plate.every_ms);
    FrameEveryState {
        running: plate.running,
        effective_every_ms,
        override_every_ms,
        default_every_seconds: default_every_seconds(),
    }
}

/// Reads the current scheduled scene-update timer and any runtime override.
async fn get_every(State(routes): State<Arc<FrameRoutes>>) -> Response {
    let result: Result<FrameEveryState, FrameRouteError> = Ok(frame_every_state(&routes.app));
    reply(result)
}

/// Sets or clears the runtime override for the scheduled scene-update timer.
async fn set_every(State(routes): State<Arc<FrameRoutes>>, bytes: Bytes) -> Response {
    let result = match parse_body::<FrameEveryRequest>(&bytes) {
        Ok(request) => {
            let override_ms = request
                .every_seconds
                .map(|seconds| seconds.saturating_mul(1_000));
            let changed = routes
                .app
                .playground()
                .set_plate_every_override_ms(override_ms);
            let state = frame_every_state(&routes.app);
            if changed {
                routes.app.record_line(format!(
                    "PERSONA frame_every override_ms={} effective_ms={}",
                    override_ms.map_or_else(|| "default".to_owned(), |ms| ms.to_string()),
                    state.effective_every_ms
                ));
                routes.app.announce_change();
            }
            Ok(state)
        }
        Err(error) => Err(FrameRouteError::InvalidBody(error)),
    };
    if let Err(error) = &result {
        routes.app.record_line(format!(
            "PERSONA refused verb=frame_every error={}",
            error.key()
        ));
    }
    reply(result)
}

/// The frame route, asking the text service of `text`.
pub(crate) fn router_with(app: Arc<AppState>, text: Arc<TextRuntime>) -> Router {
    Router::new()
        .route(PERSONA_FRAME, post(frame))
        .route(PERSONA_FRAME_TIMING, post(timing))
        .route(PERSONA_FRAME_SCHEDULE, post(schedule))
        .route(PERSONA_FRAME_EVERY, get(get_every).post(set_every))
        .with_state(Arc::new(FrameRoutes { app, text }))
}
