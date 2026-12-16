//! Place-level and travel-stage move construction for the storyteller's next move.

use serde_json::{Value, json};

use crate::persona::story::{Question, StoryRouteError};
use crate::persona::story_way::{StoryWay, WayStage};
use crate::persona::world_experience;

use super::judges::{keep_served, keep_struck, place_served, revealable_secrets};
use super::prompts::{
    NEXT_INSTRUCTION, OTHERS_INSTRUCTION, WAY_INSTRUCTION, move_schema, next_schema,
};
use super::rules::{
    every_player_said, every_player_spoke, next_place, open_side, parse_move, parse_next,
    players_own, revealable_fact, strikes, turn_speakers,
};
use super::turn::{Turn, settle_move};
use super::types::{Departure, Handed, LINES_EACH_TO_LEAVE, MoveKind, NextMove};

/// The game master's next move at a place: who may move, whether the place is served (the pace
/// judge) and whether its danger strikes now.
pub(super) async fn place_move(
    turn: &Turn<'_>,
    places: &[String],
) -> Result<NextMove, StoryRouteError> {
    let (request, view) = (turn.request, turn.view);
    let (stored, asked, present) = (&view.stored, &view.asked, &view.present);
    let is_player = |handle: &str| turn.is_player(handle);
    let (said_before, said_here) = turn.said();
    let last = turn.last();
    // Turns go round by what was said here (dungeon run 1: counted over the whole story, a
    // player who had said much at the last place never had a turn at this one, and since a place
    // is left only once every player has spoken there, it was never left).
    // TODO(DEV-12): a test that the rotation counts only the lines said at the place.
    let speakers = turn_speakers(
        present,
        said_here,
        (request.opening, last.as_deref()),
        &is_player,
    );
    let place_dressing: Vec<String> = stored
        .scenes
        .iter()
        .find(|place| place.id == request.place)
        .map(|place| place.dressing.clone())
        .unwrap_or_default();
    let last_place = next_place(&request.place, places).is_none();
    // Every player has had their turns here: a middle place is left; at the last place the danger
    // strikes first, and only after someone who is no player has acted is the end judged (run
    // 110: the end was judged reached though the trap never sprang).
    let turns_had = every_player_said(said_here, present, &is_player, LINES_EACH_TO_LEAVE);
    // Who the danger holds, and so who makes the strike move: the story's culprit when they are
    // here, else whoever is here and no player, a trap's keeper (dungeon run 7: the torchbearer
    // was given the strike, said "I'll keep the light steady", and the rival never stepped out).
    let is_culprit = |handle: &str| {
        view.handles
            .id_of(handle)
            .is_some_and(|id| id == stored.culprit)
    };
    let culprit_here = present.iter().any(|handle| is_culprit(handle));
    let holds_danger = |handle: &str| {
        if culprit_here {
            is_culprit(handle)
        } else {
            !is_player(handle)
        }
    };
    // What play has found so far: the stored story's record (`story clues`).
    let findings = &stored.findings;
    // The pace judge is asked once everyone has spoken here: before the last place only while
    // the turns are not all had (they leave it served), at the last place always, since whether
    // the danger has struck is its judgement of what happened, never who spoke last (dungeon
    // run 7: any line of the culprit's would have counted as the strike).
    let spoke = !request.opening && every_player_spoke(said_here, (present, &speakers), &is_player);
    // At a seated table a middle place judged served stays served: it is not judged again.
    let kept_served = stored.served.contains(&request.place);
    let pace = if spoke && (last_place || !turns_had) && !kept_served {
        Some(
            place_served(
                turn.route,
                asked,
                (&request.place, present, findings),
                (said_before, said_here),
            )
            .await?,
        )
    } else {
        None
    };
    // Once judged, the strike stays: a later judgement of fewer lines never orders it again. At
    // a seated table's middle place the danger is put to the party by the host itself, once
    // (`danger_now` below), so the pace judge's reading of a strike is not kept there.
    let kept_struck = stored.struck.contains(&request.place);
    let judged_struck = (last_place || !stored.seated()) && pace.is_some_and(|pace| pace.struck);
    let struck = kept_struck || judged_struck;
    if struck && !kept_struck {
        keep_struck(turn.routes, &request.place).await?;
    }
    let judged_served = if last_place {
        // The latched strike: once recorded, a later judgement of other lines never undoes
        // it, or the end could never be reached.
        struck && pace.is_some_and(|pace| pace.served)
    } else {
        turns_had || pace.is_some_and(|pace| pace.served)
    };
    let served = kept_served || spoke && judged_served;
    // At a seated table a served middle place is left when a player says so, on their own move
    // read as setting off (`story phase set_off=true`), never on a move of the game master's
    // (live run 4: the captain led the party off with a ledger still unread). Until then the way
    // on is open: play goes round as before, the players' asks say the place is served, and the
    // others are asked as at a place that is not left.
    let way_open = stored.seated() && served && !last_place;
    if way_open && !kept_served {
        keep_served(turn.routes, &request.place).await?;
    }
    // The players set off by their own choice: a served place is left on a player's move (run
    // 96: the guard was given "you set off").
    let leavers: Vec<String> = speakers
        .iter()
        .filter(|id| is_player(id))
        .cloned()
        .collect();
    // At the last place, once every player has had their turns there, the danger strikes: this
    // move is made by one the danger holds (run 110: the players kept looking and the trap never
    // sprang).
    let strike_now = last_place && turns_had && !struck;
    let strikers: Vec<String> = present
        .iter()
        .filter(|handle| holds_danger(handle))
        .cloned()
        .collect();
    let speakers = if served && !leavers.is_empty() && !way_open {
        leavers
    } else if strike_now && !strikers.is_empty() {
        strikers.clone()
    } else {
        speakers
    };
    // Where the players set off for, when the place is left (run 104: a set-off named the last
    // place, skipping the next; at the last place a served move ends the story, never leaves).
    let leaving = served && !way_open;
    let going_to: Option<&str> = leaving
        .then(|| next_place(&request.place, places))
        .flatten()
        .and_then(|id| asked.scenes.iter().find(|scene| scene.id == id))
        .map(|scene| scene.place.as_str());
    let departure = going_to.map_or(Departure::Staying, |to| Departure::Leaving { to });
    // What is on show here that nobody has looked at yet (dungeon run 5: at the vault the players
    // kept watching a door and never looked at the two charters the story's end turns on).
    let unseen_here: Vec<&str> = asked
        .beats
        .iter()
        .filter(|beat| beat.scene == request.place)
        .flat_map(|beat| beat.exhibits.iter())
        .filter(|id| !findings.is_seen(id))
        .filter_map(|id| asked.evidence.iter().find(|piece| &piece.id == id))
        .map(|piece| piece.up_close.as_str())
        .collect();
    // Once the danger has struck at the last place, the secrets of those here play has made
    // revealable, so the players confront their holders with the proof (run 25).
    let struck_here = last_place && struck;
    let revealable = if struck_here {
        revealable_secrets(turn).await?
    } else {
        Vec::new()
    };
    // A seated player's move is their own: when only they may move, the game master is not
    // asked for a goal nobody plays (live run 2: three model calls, 67 s, before the first ask).
    // A player's own move, saying whether the place is served; with the way on open it leaves
    // nothing by itself.
    let players_own_move = |player: &str| {
        let own = players_own(player, served, (&request.place, places));
        NextMove {
            move_to: own.move_to.filter(|_| leaving),
            ..own
        }
    };
    // The danger of a seated table's middle place plays once, as the place first gives what it
    // has (live run 6: only the last place's danger ever struck, so the pressing crowd, the loft
    // boards and the stirring river were never put to the party). The move is a player's own:
    // the dungeon master tells the danger and that seat is asked what it does about it, with the
    // way on open throughout.
    let has_danger = stored
        .scenes
        .iter()
        .any(|place| place.id == request.place && !place.danger.trim().is_empty());
    if way_open
        && has_danger
        && !kept_struck
        && let Some(player) = turn.player_to_hand(said_here, last.as_deref())
    {
        keep_struck(turn.routes, &request.place).await?;
        turn.record_handed(&player, 0, Handed::Danger);
        turn.routes.app.record_line(format!(
            "PERSONA story_danger place={} to={} way_on=open",
            request.place,
            turn.id_of(&player)
        ));
        return Ok(NextMove {
            danger: true,
            ..players_own_move(&turn.id_of(&player))
        });
    }
    if let Some(player) = turn.players_turn(&speakers) {
        turn.record_handed(player, 0, Handed::PlayersTurn);
        return Ok(players_own_move(&turn.id_of(player)));
    }
    let others_only = turn.others_only(&speakers);
    // The move of someone who is no player is built on what was said and what is in sight: the
    // story's hidden side is not put in front of it (live run 4: about 50 goals in a row planned
    // around a secret or a clue nobody had raised, each refused by the knowledge judge). The
    // strike and what follows it are the plot's, and keep the whole story.
    let open_side = (others_only && !strike_now && !struck_here).then(|| open_side(asked));
    let asked = open_side.as_ref().unwrap_or(asked);
    let pending_encounters: Vec<Value> =
        df_narrative::pending_encounters_at(&asked.encounters, &stored.steering, &request.place)
            .into_iter()
            .map(|enc| {
                json!({
                    "id": enc.id,
                    "kind": enc.kind.key(),
                    "setup": enc.setup,
                    "stakes": enc.stakes,
                    "trigger": enc.trigger,
                    "participants": enc.participants,
                })
            })
            .collect();
    let ready_surprises: Vec<Value> = if others_only {
        Vec::new()
    } else {
        df_narrative::ready_surprises_at(&asked.surprises, &stored.steering, &request.place)
            .into_iter()
            .map(|surprise| {
                json!({
                    "id": surprise.id,
                    "kind": surprise.kind.key(),
                    "foreshadowing": surprise.foreshadowing,
                    "trigger_condition": surprise.trigger_condition,
                    "truth_shift": surprise.truth_shift,
                    "affected_characters": surprise.affected_characters,
                })
            })
            .collect()
    };
    let next_encounter_ref =
        df_narrative::pending_encounters_at(&stored.encounters, &stored.steering, &request.place)
            .into_iter()
            .next();
    let next_encounter = next_encounter_ref.map(|enc| enc.id.clone());
    let next_battle_preset = next_encounter_ref.and_then(|enc| enc.battle_preset.clone());
    let next_surprise =
        df_narrative::ready_surprises_at(&stored.surprises, &stored.steering, &request.place)
            .into_iter()
            .next()
            .map(|surprise| surprise.id.clone());
    let mut facts = json!({
        "story": asked, "cast": view.cast, "place": request.place, "places": asked.scenes,
        "genre": stored.genre.key(), "tension": stored.steering.tension,
        "pending_encounters": pending_encounters,
        "ready_surprises": ready_surprises,
        "present": present, "earlier": said_before, "recent": said_here, "served": leaving,
        "next_place": next_place(&request.place, places), "strike_now": strike_now,
        "seen": findings.seen_ids(), "worked_out": findings.worked_out_ids(),
        "unseen_here": unseen_here, "players_at_table": stored.seated(),
        "revealable": revealable_fact(struck_here, &revealable, &view.handles),
        "world_experience": world_experience::prompt_cue_json_for_state(&turn.routes.app, stored)
    });
    // What only a close look or a working out serves is the players': it is not put in front of
    // the move of someone who is no player.
    if let Some(facts) = facts.as_object_mut().filter(|_| others_only) {
        for only_a_look in ["unseen_here", "seen", "worked_out", "ready_surprises"] {
            facts.remove(only_a_look);
        }
    }
    let question = Question {
        operation: "story_next",
        instruction: if others_only {
            OTHERS_INSTRUCTION.as_str()
        } else {
            NEXT_INSTRUCTION.as_str()
        },
        schema: next_schema((&speakers, present), &MoveKind::offered(others_only)),
    };
    let read = |answer: &Value| {
        parse_next(
            answer,
            (&speakers, present),
            (&request.place, places),
            leaving,
        )
        .map(|next| NextMove {
            strike: strikes(strike_now, &strikers, &next.speaker),
            ..next
        })
    };
    let own = turn
        .player_to_hand(said_here, last.as_deref())
        .map(|player| players_own_move(&player));
    let next = settle_move(
        turn,
        (&question, facts, read),
        (departure, own),
        &place_dressing,
    )
    .await?;
    // The place is served whoever moves while its way on is open.
    Ok(NextMove {
        served,
        encounter: next_encounter,
        battle_preset: next_battle_preset,
        surprise: if strike_now || struck_here {
            next_surprise
        } else {
            None
        },
        ..next
    })
}

/// The game master's next move at `stage` (the `at`th, from 0) of `way`: the players talk as they
/// go, look at the thing worth a look or react to what they see.
pub(super) async fn way_move(
    turn: &Turn<'_>,
    (way, at, stage): (&StoryWay, usize, &WayStage),
) -> Result<NextMove, StoryRouteError> {
    let view = turn.view;
    let (_, said_here) = turn.said();
    let last = turn.last();
    // The players lead on the way as at a place: whoever of them is behind on this stretch, and
    // nobody twice running.
    let speakers = turn_speakers(
        &view.present,
        said_here,
        (false, last.as_deref()),
        &|handle: &str| turn.is_player(handle),
    );
    let place_of = |id: &str| {
        view.asked
            .scenes
            .iter()
            .find(|scene| scene.id == id)
            .map(|scene| scene.place.as_str())
    };
    // At a seated table the party travels alone: nothing in the stored story says who goes with
    // it, so nobody of the place left is given a move on the way (live run 4: the phone offered
    // the six market people to talk to on the lane).
    let speakers = if view.stored.seated() {
        let seated = |handles: &[String]| -> Vec<String> {
            handles
                .iter()
                .filter(|handle| turn.is_seated_player(handle))
                .cloned()
                .collect()
        };
        Some(seated(&speakers))
            .filter(|behind| !behind.is_empty())
            .unwrap_or_else(|| seated(&view.present))
    } else {
        speakers
    };
    let in_sight: Vec<String> = std::iter::once(stage.sight.clone())
        .chain(stage.worth_a_look.clone())
        .collect();
    // On the way as at a place, a seated player's move is their own, and the move of someone who
    // is no player is asked with nothing to look at in front of it.
    // TODO(DEV-12): a route test of a seated player's own move and of the narrowed ask on the way.
    let on_the_way = (turn.request.place.as_str(), [].as_slice());
    if let Some(player) = turn.players_turn(&speakers) {
        turn.record_handed(player, 0, Handed::PlayersTurn);
        return Ok(players_own(&turn.id_of(player), false, on_the_way));
    }
    let others_only = turn.others_only(&speakers);
    let worth_a_look = stage.worth_a_look.as_ref().filter(|_| !others_only);
    let findings = &view.stored.findings;
    let facts = json!({
        "story": view.asked, "cast": view.cast, "present": view.present, "recent": turn.recent,
        "way": {
            "from": place_of(&way.from), "toward": place_of(&way.to), "stage": at + 1,
            "stages": way.stages.len(), "sight": stage.sight, "worth_a_look": worth_a_look
        },
        "seen": findings.seen_ids(), "worked_out": findings.worked_out_ids(),
        "players_at_table": view.stored.seated()
    });
    let question = Question {
        operation: "story_way_move",
        instruction: WAY_INSTRUCTION,
        schema: move_schema((&speakers, &view.present), &MoveKind::offered(others_only)),
    };
    let read = |answer: &Value| parse_move(answer, (&speakers, &view.present));
    let own = turn
        .player_to_hand(said_here, last.as_deref())
        .map(|player| players_own(&player, false, on_the_way));
    settle_move(
        turn,
        (&question, facts, read),
        (Departure::Travelling, own),
        &in_sight,
    )
    .await
}
