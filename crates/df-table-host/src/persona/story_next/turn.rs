//! Turn state, move settling loop (handle/name/knowledge/look validation), route handler, and
//! CLI client for `POST /dev/persona/story/next`.

use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::State;
use axum::response::Response;
use serde_json::{Value, json};

use crate::blocking::run_owned;
use crate::dev::DevError;
use crate::dev_client::{post_json, reply_value};
use crate::dev_http::{parse_body, reply};
use crate::persona::judge_route::judge_route;
use crate::persona::story::{
    AuthorView, Question, ROOM, StoryError, StoryRouteError, StoryRoutes, ask_once, author_view,
    malformed, names_in, picture_cast, refused,
};
use crate::persona::story_way::{PlayPhase, current_stage, keep_phase, set_off};
use crate::text::TextRoute;

use super::judges::beyond_knowledge;
use super::place::{place_move, way_move};
use super::prompts::UNPLAYED;
use super::rules::{
    fewest_spoken, lines_of, own_part, party_found, tell_only_who_is_here, the_look, told_aloud,
};
use super::types::{
    Departure, Handed, MAXIMUM_REFUSED_MOVES, MoveKind, NOT_A_PLAYERS_LOOK, NextMove, NextReply,
    NextRequest, PERSONA_STORY_NEXT, PLAYER, PLAYERS_OWN_GOAL,
};

/// One turn of the game master: the request, the story as the storyteller sees it, what was said
/// (under handles) and the route its questions go to.
pub(super) struct Turn<'a> {
    pub(super) routes: &'a StoryRoutes,
    pub(super) request: &'a NextRequest,
    pub(super) view: &'a AuthorView,
    pub(super) recent: &'a [String],
    pub(super) route: &'a TextRoute,
}

impl Turn<'_> {
    /// Whether `handle` is one of the players.
    pub(super) fn is_player(&self, handle: &str) -> bool {
        self.view.handles.id_of(handle).is_some_and(|id| {
            self.view
                .stored
                .characters
                .iter()
                .any(|character| character.id == id && character.part == PLAYER)
        })
    }

    /// The lines said before play came where it is (a place, or a stage of the way) and since;
    /// `arrived` was checked against `recent`.
    pub(super) fn said(&self) -> (&[String], &[String]) {
        self.recent.split_at(self.request.arrived)
    }

    /// Who made the last move, under their handle.
    pub(super) fn last(&self) -> Option<String> {
        self.request
            .after
            .as_deref()
            .map(|id| self.view.handles.shown(id))
    }

    /// The id of whoever goes by `handle`.
    pub(super) fn id_of(&self, handle: &str) -> String {
        self.view
            .handles
            .id_of(handle)
            .unwrap_or_else(|| handle.to_owned())
    }

    /// Whether `handle` is a player seated at the table: a seat's hero, whose own player decides
    /// what they do.
    pub(super) fn is_seated_player(&self, handle: &str) -> bool {
        self.is_player(handle)
            && crate::seat::scenario::hero_of_persona(&self.id_of(handle)).is_some()
    }

    /// Whether only people who are no players may make a move of `speakers`, at a table whose
    /// players are seated: the game master is then asked for talk or an act, with no look in
    /// front of it.
    pub(super) fn others_only(&self, speakers: &[String]) -> bool {
        self.view.stored.seated() && !speakers.iter().any(|handle| self.is_player(handle))
    }

    /// The seated player whose own move it is when only seated players may make a move of
    /// `speakers`: the first of them (those who have said least, in the order they are there).
    pub(super) fn players_turn<'s>(&self, speakers: &'s [String]) -> Option<&'s String> {
        speakers
            .iter()
            .all(|handle| self.is_seated_player(handle))
            .then(|| speakers.first())
            .flatten()
    }

    /// The seated player there whom a move is handed to when the game master's answers are
    /// given up: of those who did not make the last move (of all of them, when nobody else is
    /// seated), whoever has said least of `said_here`.
    pub(super) fn player_to_hand(
        &self,
        said_here: &[String],
        last: Option<&str>,
    ) -> Option<String> {
        let seated: Vec<String> = self
            .view
            .present
            .iter()
            .filter(|handle| self.is_seated_player(handle))
            .cloned()
            .collect();
        let waiting: Vec<String> = seated
            .iter()
            .filter(|handle| Some(handle.as_str()) != last)
            .cloned()
            .collect();
        let pool = if waiting.is_empty() { seated } else { waiting };
        fewest_spoken(said_here, &pool, &|handle: &str| self.is_player(handle))
            .into_iter()
            .next()
    }

    /// Records that the move went to `player` (a handle) with no goal judged, after `refused`
    /// answers of the game master were refused in a row.
    pub(super) fn record_handed(&self, player: &str, refused: usize, why: Handed) {
        self.routes.app.record_line(format!(
            "PERSONA story_next_handed place={} to={} after_refusals={refused} why={}",
            self.request.place,
            self.id_of(player),
            why.key()
        ));
    }
}

/// Asks the game master for the next move of `request` where play is (the host's phase: at a
/// place, or on the way), checks it, and keeps where play is after it: a set-off puts play on the
/// way to the next place (or there, for a plot with no ways), and a move on the way counts toward
/// its stage.
async fn next_move(
    routes: &StoryRoutes,
    request: &NextRequest,
) -> Result<NextMove, StoryRouteError> {
    let bad = |cause| StoryRouteError::BadRequest { cause };
    let mut view = author_view(routes, &request.present).await?;
    let places: Vec<String> = view
        .stored
        .scenes
        .iter()
        .map(|place| place.id.clone())
        .collect();
    if !places.contains(&request.place) {
        return Err(bad(malformed(format!(
            "'{}' is not one of the story's places",
            request.place
        ))));
    }
    // Play flows: no move scripted for a scene (`story moves`) is given to follow.
    for beat in &mut view.asked.beats {
        beat.leads.clear();
        beat.moves.clear();
    }
    let recent = tell_only_who_is_here(&mut view, &request.recent);
    // Nothing has been said yet where play opens.
    if request.arrived > recent.len() {
        return Err(bad(malformed(format!(
            "arrived={} is past the {} lines said",
            request.arrived,
            recent.len()
        ))));
    }
    // Where play is, is the host's: play begins at the request's place, and is then wherever the
    // host keeps it (a runner restarted on a story played before is refused, not misled).
    let phase = view
        .stored
        .phase
        .clone()
        .unwrap_or_else(|| PlayPhase::Place {
            place: request.place.clone(),
        });
    if phase.place() != request.place {
        return Err(bad(malformed(format!(
            "play is at '{}', not '{}' (persona story reset starts a run clean)",
            phase.place(),
            request.place
        ))));
    }
    let route = judge_route(&routes.text, request.model.as_deref())?;
    let turn = Turn {
        routes,
        request,
        view: &view,
        recent: &recent,
        route: &route,
    };
    let stage = current_stage(&view.stored.ways, Some(&phase));
    // Two people make a scene, but for a party that travels alone: on the way at a seated table
    // a party of one is one person there, and the move is the player's own (`way_move`), with
    // nobody asked (live run 5: three refused asks at every move of the way).
    let travels_alone = stage.is_some()
        && view.stored.seated()
        && view
            .present
            .iter()
            .any(|handle| turn.is_seated_player(handle));
    if view.present.len() < 2 && !travels_alone {
        return Err(bad(malformed(
            "fewer than two people of the story are in the shown scene".to_owned(),
        )));
    }
    let started = Instant::now();
    if request.opening && stage.is_none() {
        crate::world::routes::show_party_strip(&routes.app, &request.place).await;
    }
    let next = match stage {
        Some(on_the_way) => way_move(&turn, on_the_way).await?,
        None => place_move(&turn, &places).await?,
    };
    let after = match &next.move_to {
        Some(to) => set_off(&view.stored.ways, &request.place, to),
        None => phase.after_move(),
    };
    if view.stored.phase.as_ref() != Some(&after) {
        keep_phase(routes, view.stored.phase.clone(), after).await?;
    }
    routes.app.record_line(format!(
        "PERSONA story_next place={} stage={} served={} speaker={} to={} move_to={} end={} \
         strike={} danger={} kind={} duration_ms={}",
        request.place,
        stage.map_or("-", |(_, _, stage)| stage.id.as_str()),
        next.served,
        next.speaker,
        next.to,
        next.move_to.as_deref().unwrap_or("-"),
        next.end,
        next.strike,
        next.danger,
        next.kind.map_or("-", MoveKind::key),
        started.elapsed().as_millis()
    ));
    Ok(next)
}

/// Asks `question` with `facts` until a move `read` reads stands the checks: no handle and no
/// name in its goal (a handle is put as that person's look), and nothing its speaker could not
/// know, by their guidance and secrets, what was said, `in_sight` and who is there, nor a goal
/// against `departure`; and, in a story played from seats, no `look` or `work_out` move by
/// someone who is no player ([`NOT_A_PLAYERS_LOOK`]), refused before any judge is asked. A move
/// the game master gives a seated player is theirs: it stands at once as their own move, with no
/// goal judged. After [`MAXIMUM_REFUSED_MOVES`] answers refused in a row, for whatever reason,
/// the game master is asked no more and the move is `own`, a seated player's own, when someone
/// seated is there; with nobody seated there it is asked until a move stands. A goal the speaker
/// of the move before could not play (`NextRequest::unplayed`) is told as a refusal from the
/// first ask. The move comes back under the characters' ids, with every refusal.
pub(super) async fn settle_move(
    turn: &Turn<'_>,
    (question, mut facts, read): (
        &Question,
        Value,
        impl Fn(&Value) -> Result<NextMove, StoryError>,
    ),
    (departure, own): (Departure<'_>, Option<NextMove>),
    in_sight: &[String],
) -> Result<NextMove, StoryRouteError> {
    let view = turn.view;
    let (handles, cast) = (&view.handles, &view.cast);
    let (_, said_here) = turn.said();
    // Who is there, as anyone can see them (run 80: the judge refused a goal for calling the
    // guard by his look, since nothing told it how he looks).
    let people_there: Vec<Value> = cast
        .iter()
        .filter(|public| view.present.contains(&public.id))
        .map(|public| json!({"id": public.id, "looks": public.job}))
        .collect();
    let ask = async |facts: Value| -> Result<Result<NextMove, StoryError>, StoryRouteError> {
        let mut next = match ask_once(turn.route, question, facts, &read).await? {
            Ok(next) => next,
            Err(cause) => return Ok(Err(cause)),
        };
        // At a table whose players are seated the evidence is theirs to examine: by the kind the
        // storyteller gave its move, never by the goal's words.
        let examines = next.kind.is_some_and(MoveKind::examines);
        if view.stored.seated() && examines && !turn.is_player(&next.speaker) {
            let cause = malformed(format!(
                "{NOT_A_PLAYERS_LOOK}: {} is no player, so their move is talk or act; looking \
                 closely at a thing, reading it or working it out is a player's own move",
                next.speaker
            ));
            return Ok(Err(cause));
        }
        // A seated player's move is their own: its goal is never played or shown, so none is
        // kept or judged.
        if turn.is_seated_player(&next.speaker) {
            return Ok(Ok(NextMove {
                to: ROOM.to_owned(),
                kind: None,
                goal: PLAYERS_OWN_GOAL.to_owned(),
                strike: false,
                ..next
            }));
        }
        // A handle in a goal would point at someone else in the speaker's own prompt: it is put
        // as that person looks (dungeon run 6: refusing it cost a dozen asks a place), and only a
        // handle with no look to put is refused: the cast holds who is there, each under their
        // handle, so the handle of someone not here stays and is refused.
        next.goal = handles.with_looks(&next.goal, |id| {
            let called = handles.shown(id);
            cast.iter()
                .find(|public| public.id == called)
                .map(|public| the_look(&public.job))
        });
        if handles.carried_by(&next.goal) {
            return Ok(Err(malformed(
                "the goal calls someone by a handle (person-N); say them by their look",
            )));
        }
        let named = names_in(turn.route, std::slice::from_ref(&next.goal), &view.names).await?;
        if let Some((_, name)) = named.first() {
            return Ok(Err(malformed(format!(
                "the goal calls someone {name}, though the speaker may not know that name"
            ))));
        }
        // What the speaker could know: their own guidance and secrets, what was said, what is in
        // sight here (run 78: a player asked after a sight nobody had mentioned).
        let speaker = view
            .asked
            .characters
            .iter()
            .find(|character| character.id == next.speaker);
        let own_looks = cast
            .iter()
            .find(|public| public.id == next.speaker)
            .map(|public| &public.job);
        let knows = json!({
            "own_looks": own_looks,
            "own_part": own_part(&view.asked, &next.speaker, &turn.request.place),
            "guidance": speaker.map(|character| &character.guidance),
            "own_secrets": speaker
                .map(|character| character.secrets.iter().map(|secret| &secret.text).collect())
                .unwrap_or_else(Vec::new),
            "party_found": party_found(&view.stored, turn.is_player(&next.speaker)),
            "said": turn.recent,
            // What everyone present heard: the hook and the dungeon master's lines here (live
            // run 7: three opening moves were refused as asking after the bell and the reward
            // the hook had just read out to the square).
            "told_aloud": told_aloud(&view.asked, &turn.request.place),
            // What was said where play is, and what the speaker said of it: an answer given
            // is not given again, and nothing asked elsewhere is owed here (live run 6: the
            // ferryman answered one question five times, and at the tower the wizard answered
            // what the captain had been asked in the square).
            "said_here": said_here,
            "own_said": lines_of(said_here, &next.speaker),
            "in_sight": in_sight,
            "people_there": people_there,
            // A strike move tells the place's danger as it happens (live run 4: three strike
            // goals in a row were refused, the river's turning "not yet known").
            // TODO(DEV-12): a route test of a strike move: the knowledge judge is told
            // striking_now, and no other move is.
            "striking_now": next
                .strike
                .then(|| view.asked.scenes.iter().find(|scene| scene.id == turn.request.place))
                .flatten()
                .map(|scene| &scene.danger),
        });
        Ok(
            match beyond_knowledge(turn.route, &next.goal, knows, departure).await? {
                None => Ok(next),
                Some(why) => Err(malformed(why)),
            },
        )
    };
    // A refused answer is asked again with every reason so far until a move stands: the judges
    // are strict, and no count of retries was always enough (runs 82, 90 and 91). A goal the
    // speaker of the move before could not play is the first reason.
    let mut refusals: Vec<String> = turn
        .request
        .unplayed
        .iter()
        .map(|goal| format!("{UNPLAYED}: {goal}"))
        .collect();
    if !refusals.is_empty() {
        facts["previous_refusal"] = json!(refusals.join("; "));
    }
    // The answers refused in a row here: at a seated table the bound of the asking.
    let mut refused_running = 0;
    let next = loop {
        match ask(facts.clone()).await? {
            Ok(next) => {
                if next.kind.is_none() {
                    turn.record_handed(&next.speaker, refused_running, Handed::Chosen);
                }
                break next;
            }
            Err(cause) => {
                refused_running += 1;
                refusals.push(cause.to_string());
                if refused_running >= MAXIMUM_REFUSED_MOVES
                    && let Some(own) = &own
                {
                    turn.record_handed(&own.speaker, refused_running, Handed::RefusedMoves);
                    break own.clone();
                }
                // Why, as the engine's own words before any judge's detail: no story text.
                let why = cause.to_string();
                let why = why.split(':').nth(1).unwrap_or(&why).trim();
                turn.routes.app.record_line(format!(
                    "PERSONA story_next_retried place={} why=\"{why}\"",
                    turn.request.place
                ));
                facts["previous_refusal"] = json!(refusals.join("; "));
            }
        }
    };
    // Every id was checked against the handles of who is there (`parse_move`).
    let back = |called: &str| handles.id_of(called).unwrap_or_else(|| called.to_owned());
    Ok(NextMove {
        speaker: back(&next.speaker),
        to: if next.to == ROOM {
            next.to
        } else {
            back(&next.to)
        },
        refused: refusals,
        ..next
    })
}

pub(in crate::persona) async fn post_next(
    State(routes): State<Arc<StoryRoutes>>,
    bytes: Bytes,
) -> Response {
    let result = match parse_body::<NextRequest>(&bytes) {
        Ok(request) => {
            let owned = Arc::clone(&routes);
            run_owned(
                async move { next_move(&owned, &request).await },
                StoryRouteError::Stopped,
            )
            .await
        }
        Err(error) => Err(StoryRouteError::InvalidBody(error)),
    };
    refused(&routes.app, &result);
    reply(result)
}

/// `persona story next <place>`: the game master's next move where play is, with who is there
/// read from the shown picture, as `key=value` lines the market runner reads.
pub(in crate::persona) async fn next_story_move(
    port: u16,
    mut request: NextRequest,
) -> Result<String, DevError> {
    (_, request.present) = picture_cast(port).await?;
    let reply: NextReply = post_json(port, PERSONA_STORY_NEXT, &request).await?;
    let next = reply_value(reply)?;
    let refused: String = next
        .refused
        .iter()
        .map(|why| format!("\nrefused={why}"))
        .collect();
    Ok(format!(
        "speaker={}\nto={}\nserved={}\nmove_to={}\nend={}\nstrike={}\ndanger={}\nencounter={}\n\
         battle_preset={}\nkind={}\ngoal={}{refused}",
        next.speaker,
        next.to,
        next.served,
        next.move_to.as_deref().unwrap_or("-"),
        next.end,
        next.strike,
        next.danger,
        next.encounter.as_deref().unwrap_or("-"),
        next.battle_preset.as_deref().unwrap_or("-"),
        next.kind.map_or("-", MoveKind::key),
        next.goal
    ))
}
