//! Pure rules, parsing, turn rotation, knowledge/pace/revealable answer readers, and author-view
//! projections for the storyteller's next move.

use serde_json::{Value, json};

use crate::persona::handles::Handles;
use crate::persona::reveal::read_verdicts;
use crate::persona::story::{
    AuthorView, HeldSecret, ROOM, Revealable, Story, StoryError, flag_of, malformed, text_of,
    with_ids,
};
use crate::persona::story_clues::Findings;

use super::prompts::NOT_HERE;
use super::types::{Departure, JUDGE_ATTEMPTS, MoveKind, NextMove, PLAYERS_OWN_GOAL, Pace};

/// How someone is said by their look, from their public job (`Role: a dark-haired woman ...`):
/// the look after the role, as `the ...`.
pub(in crate::persona) fn the_look(job: &str) -> String {
    let look = job.split_once(": ").map_or(job, |(_, look)| look).trim();
    match look.strip_prefix("a ").or_else(|| look.strip_prefix("an ")) {
        Some(rest) => format!("the {rest}"),
        None => look.to_owned(),
    }
}

/// The place after `place` in the story's order, or `None` at its last place.
pub(in crate::persona) fn next_place(place: &str, places: &[String]) -> Option<String> {
    places
        .iter()
        .position(|known| known == place)
        .and_then(|at| places.get(at + 1))
        .cloned()
}

/// Reads the game master's answer: the speaker is one of `speakers` (everyone there, or only the
/// players there when a player must move), the listener is someone else there (or the room), the
/// goal says something. `served` is the pace judge's reading, which the move was chosen by: a
/// served place is left for the next of `places` (run 92: asked to choose it, the game master
/// would not, over hundreds of tries), and at the last place the story ends.
pub(in crate::persona) fn parse_next(
    answer: &Value,
    chooses: (&[String], &[String]),
    (place, places): (&str, &[String]),
    served: bool,
) -> Result<NextMove, StoryError> {
    let next = parse_move(answer, chooses)?;
    let (move_to, end) = leaves(served, (place, places), flag_of(answer, "end")?);
    Ok(NextMove {
        served,
        move_to,
        end,
        ..next
    })
}

/// Where a move leaves play: a served place is left for the next of `places`, and at the last of
/// them the story ends; a place not served is not left, and the story ends there only by `end`.
fn leaves(served: bool, (place, places): (&str, &[String]), end: bool) -> (Option<String>, bool) {
    match (served, next_place(place, places)) {
        (true, Some(next)) => (Some(next), false),
        (true, None) => (None, true),
        (false, _) => (None, end),
    }
}

/// A seated player's own move, by `player`: put to the room, with no kind and
/// [`PLAYERS_OWN_GOAL`], leaving a served place as any move does ([`leaves`]).
pub(super) fn players_own(player: &str, served: bool, at: (&str, &[String])) -> NextMove {
    let (move_to, end) = leaves(served, at, false);
    NextMove {
        speaker: player.to_owned(),
        to: ROOM.to_owned(),
        kind: None,
        goal: PLAYERS_OWN_GOAL.to_owned(),
        served,
        move_to,
        end,
        strike: false,
        danger: false,
        encounter: None,
        battle_preset: None,
        surprise: None,
        refused: Vec::new(),
    }
}

/// Reads a move: the speaker is one of `speakers`, the listener someone else of `present` (or
/// the room), the kind is one of [`MoveKind`], the goal says something. It neither sets off nor
/// ends the story: a move on the way
/// is read as it is, and a move at a place gets those from [`parse_next`].
pub(in crate::persona) fn parse_move(
    answer: &Value,
    (speakers, present): (&[String], &[String]),
) -> Result<NextMove, StoryError> {
    let speaker = text_of(answer, "speaker")?;
    if !speakers.contains(&speaker) {
        return Err(malformed(format!("'{speaker}' may not make this move")));
    }
    let to = text_of(answer, "to")?;
    if to != ROOM && !present.contains(&to) {
        return Err(malformed(format!("a move put to '{to}', who is not there")));
    }
    if to == speaker {
        return Err(malformed(format!("'{speaker}' puts a move to themself")));
    }
    let kind = text_of(answer, "kind")?;
    let kind = MoveKind::from_key(&kind)
        .ok_or_else(|| malformed(format!("'{kind}' is not a kind of move")))?;
    let goal = text_of(answer, "goal")?;
    if goal.trim().is_empty() {
        return Err(malformed("the move has no goal"));
    }
    Ok(NextMove {
        speaker,
        to,
        kind: Some(kind),
        goal,
        served: false,
        move_to: None,
        end: false,
        strike: false,
        danger: false,
        encounter: None,
        battle_preset: None,
        surprise: None,
        refused: Vec::new(),
    })
}

/// Whether a move by `speaker` is the danger's strike: it strikes now and `speaker` is one of
/// `strikers`, those it holds.
pub(in crate::persona) fn strikes(strike_now: bool, strikers: &[String], speaker: &str) -> bool {
    strike_now && strikers.iter().any(|striker| striker == speaker)
}

/// Who may make the next move, of `present` (handles). A place opens with someone who is no
/// player: the people already there set the scene, since newcomers know nothing to ask after yet
/// (runs 83 and 84). After someone who is no player, a player moves; the last speaker never
/// moves twice running (run 77); and play goes in rounds: while a player is behind, only the
/// players who have spoken least may move (run 78), and someone else may nudge only once every
/// player there has had the same say, the last speaker counted too (runs 79 and 81).
pub(in crate::persona) fn turn_speakers(
    present: &[String],
    recent: &[String],
    (opening, last): (bool, Option<&str>),
    is_player: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let players: Vec<String> = present.iter().filter(|id| is_player(id)).cloned().collect();
    let others: Vec<String> = present
        .iter()
        .filter(|id| !is_player(id))
        .cloned()
        .collect();
    if opening && !others.is_empty() {
        return others;
    }
    let level =
        !players.is_empty() && fewest_spoken(recent, &players, is_player).len() == players.len();
    let not_last = |id: &String| Some(id.as_str()) != last;
    let waiting: Vec<String> = players.iter().filter(|id| not_last(id)).cloned().collect();
    let behind = fewest_spoken(recent, &waiting, is_player);
    let after_other = last.is_some_and(|id| !is_player(id));
    if (after_other || !level) && !behind.is_empty() {
        return behind;
    }
    let speakers: Vec<String> = behind
        .into_iter()
        .chain(others.into_iter().filter(|id| not_last(id)))
        .collect();
    if speakers.is_empty() {
        present.to_vec()
    } else {
        speakers
    }
}

/// Of `speakers`, the players (by `is_player`, on handles) who have said the fewest of `recent`'s
/// lines (each `<id>: <line>`, labelled by id): whoever is behind has the next turn.
pub(in crate::persona) fn fewest_spoken(
    recent: &[String],
    speakers: &[String],
    is_player: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let spoken = |handle: &str| lines_by(recent, handle);
    let players: Vec<&String> = speakers.iter().filter(|id| is_player(id)).collect();
    let Some(least) = players.iter().map(|id| spoken(id)).min() else {
        return Vec::new();
    };
    players
        .into_iter()
        .filter(|id| spoken(id) == least)
        .cloned()
        .collect()
}

/// How many of `recent`'s lines (each `<id>: <line>`, labelled by id) `handle` said.
fn lines_by(recent: &[String], handle: &str) -> usize {
    lines_of(recent, handle).len()
}

/// What `handle` said of `recent` (each `<id>: <line>`, labelled by id), oldest first.
pub(super) fn lines_of<'a>(recent: &'a [String], handle: &str) -> Vec<&'a str> {
    recent
        .iter()
        .filter_map(|line| line.split_once(": "))
        .filter(|(label, _)| *label == handle)
        .map(|(_, said)| said)
        .collect()
}

/// Whether every player of `present` (by `is_player`, on handles) has said a line of `here`, the
/// lines said at this place, or will with this move: the one player yet to speak is the only one
/// of `speakers` who may make it (run 96: the last player's own move set off, but the place was
/// not left). Until then it is not left (run 93: a place was left four lines in, before any
/// player had a say there).
pub(in crate::persona) fn every_player_spoke(
    here: &[String],
    (present, speakers): (&[String], &[String]),
    is_player: &dyn Fn(&str) -> bool,
) -> bool {
    let silent: Vec<&String> = present
        .iter()
        .filter(|id| is_player(id) && lines_by(here, id) == 0)
        .collect();
    match silent.as_slice() {
        [] => true,
        [last] => speakers == [(*last).clone()],
        _ => false,
    }
}

/// Whether every player of `present` has said at least `lines` of `here`.
pub(in crate::persona) fn every_player_said(
    here: &[String],
    present: &[String],
    is_player: &dyn Fn(&str) -> bool,
    lines: usize,
) -> bool {
    present
        .iter()
        .filter(|id| is_player(id))
        .all(|id| lines_by(here, id) >= lines)
}

/// The audit line of a judge that gave no reading in [`JUDGE_ATTEMPTS`] asks.
pub(in crate::persona) fn gave_up_line(operation: &str) -> String {
    format!("PERSONA judge_gave_up operation={operation} after={JUDGE_ATTEMPTS}")
}

/// The pace judge's answer: whether the place is served and its danger has struck.
pub(in crate::persona) fn read_served(answer: &Value) -> Result<Pace, StoryError> {
    Ok(Pace {
        served: flag_of(answer, "served")?,
        struck: flag_of(answer, "struck")?,
    })
}

/// What a speaker knows of what play has found (`story.findings`): a player knows everything the
/// party has seen (what a close look showed) and worked out (what it was found to mean), at any
/// place, since the party shares what it finds (vault run: a player's goal citing a seal seen two
/// places before was refused eight times as unknown). Who else was present at a finding is not
/// kept, so anyone who is no player is given none.
pub(in crate::persona) fn party_found(story: &Story, by_player: bool) -> Value {
    let findings = &story.findings;
    let pieces = |found: fn(&Findings, &str) -> bool| {
        story
            .evidence
            .iter()
            .filter(move |piece| by_player && found(findings, &piece.id))
    };
    let seen: Vec<&str> = pieces(Findings::is_seen)
        .map(|piece| piece.up_close.as_str())
        .collect();
    let worked_out: Vec<&str> = pieces(Findings::is_worked_out)
        .map(|piece| piece.flaw.as_str())
        .collect();
    json!({"seen": seen, "worked_out": worked_out})
}

/// The knowledge judge's answer: why the goal is refused, with the judge's detail when it gave
/// one, when it goes beyond what its speaker knows, sends them to themself or repeats what was
/// done (a flag with no detail is still the judge's refusal, in the engine's own words: live run
/// 4, where it was read as no answer and the same question was asked a hundred times); or why it
/// stays though the players are leaving (the place has given what it offers), or sets off though
/// they are staying (run 99: a player led the party off before every player had spoken, and code
/// kept them there). On the way, going on is neither.
pub(in crate::persona) fn read_knowledge(
    answer: &Value,
    departure: Departure<'_>,
) -> Result<Option<String>, StoryError> {
    let flag = |key: &str| flag_of(answer, key);
    let why = match (flag("beyond")?, flag("to_self")?, flag("repeats")?) {
        (true, _, _) => "the goal holds what its speaker could not know yet",
        (false, true, _) => "the goal sends its speaker to themself",
        (false, false, true) => "the goal repeats what was already asked or done",
        (false, false, false) => {
            return Ok(match (departure, flag("sets_off")?) {
                (Departure::Leaving { .. }, false) => Some(
                    "the goal stays here, though this place has given what it offers: the \
                     players set off now"
                        .to_owned(),
                ),
                (Departure::Staying, true) => Some(
                    "the goal sets off, though this place has not yet given what it offers: the \
                     players stay and take part here"
                        .to_owned(),
                ),
                _ => None,
            });
        }
    };
    let detail = answer
        .get("detail")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|detail| !detail.is_empty());
    Ok(Some(detail.map_or_else(
        || why.to_owned(),
        |detail| format!("{why}: {detail}"),
    )))
}

/// What was told aloud to everyone at `place`, as the knowledge judge weighs a goal against it:
/// the story's hook (read to the whole place at the start) and the dungeon master's lines there,
/// oldest first.
pub(in crate::persona) fn told_aloud(asked: &Story, place: &str) -> Value {
    let narrated: Vec<&str> = asked
        .narration
        .iter()
        .filter(|narration| narration.place == place)
        .map(|narration| narration.line.as_str())
        .collect();
    json!({"hook": asked.hook, "narrated_here": narrated})
}

/// The speaker's own part in the plot, as the knowledge judge weighs a goal against it: their
/// part and role in `asked` (under handles) and, when they are the story's culprit, the danger of
/// `place`, so a goal naming that part as someone else is sent to themself (run 24: "before the
/// rival can take it", given to the rival). Null for someone the plot has no part for.
pub(in crate::persona) fn own_part(asked: &Story, speaker: &str, place: &str) -> Value {
    let Some(character) = asked
        .characters
        .iter()
        .find(|character| character.id == speaker)
    else {
        return Value::Null;
    };
    let danger = (asked.culprit == speaker)
        .then(|| asked.scenes.iter().find(|scene| scene.id == place))
        .flatten()
        .map(|scene| scene.danger.as_str());
    json!({"part": character.part, "role": character.role, "danger": danger})
}

/// The kept revealable judgement, when it was made at `place` on `found` findings (seen and
/// worked out): it still stands and is not asked again.
pub(in crate::persona) fn still_judged<'a>(
    kept: Option<&'a Revealable>,
    place: &str,
    found: usize,
) -> Option<&'a [HeldSecret]> {
    kept.filter(|kept| kept.place == place && kept.findings == found)
        .map(|kept| kept.secrets.as_slice())
}

/// The revealable judge's answer: one verdict for each of `ids`, read as the line's reveal judge
/// reads it (`reveal::read_verdicts`), and the ids whose conditions hold.
pub(in crate::persona) fn read_revealable(
    answer: &Value,
    ids: &[&str],
) -> Result<Vec<String>, StoryError> {
    let early = read_verdicts(answer, ids).map_err(|why| malformed(why.to_string()))?;
    Ok(ids
        .iter()
        .filter(|id| !early.iter().any(|(early, _)| early == *id))
        .map(|id| (*id).to_owned())
        .collect())
}

/// The game master's `revealable` fact: once the danger has struck, the secrets play has made
/// revealable, each with its holder's handle; null before.
pub(in crate::persona) fn revealable_fact(
    struck: bool,
    revealable: &[HeldSecret],
    handles: &Handles,
) -> Value {
    if !struck {
        return Value::Null;
    }
    revealable
        .iter()
        .map(|held| json!({"holder": handles.shown(&held.holder), "secret": held.secret}))
        .collect()
}

/// The story, the cast and `recent` (each `<id>: <line>`) as the game master is told them where
/// play is: someone of the story who is not among `view.present` keeps their part, marked
/// [`NOT_HERE`] with their handle withheld, and is left out of the cast; the lines they said are
/// labelled not here too. Everyone there keeps their handle.
pub(in crate::persona) fn tell_only_who_is_here(
    view: &mut AuthorView,
    recent: &[String],
) -> Vec<String> {
    let present = &view.present;
    let here = |handle: &str| {
        if present.iter().any(|there| there == handle) {
            handle.to_owned()
        } else {
            NOT_HERE.to_owned()
        }
    };
    view.asked = with_ids(view.asked.clone(), here);
    view.cast.retain(|public| present.contains(&public.id));
    recent
        .iter()
        .map(|line| {
            let shown = view.handles.recent_line(line);
            match shown.split_once(": ") {
                Some((label, said)) if view.handles.id_of(label).is_some() => {
                    format!("{}: {said}", here(label))
                }
                _ => shown,
            }
        })
        .collect()
}

/// The story with its hidden side left out, as the game master is told it for a move only
/// someone who is no player may make at a seated table: no truth, culprit or motive, nobody's
/// secrets, no evidence or what a beat turns on, and nothing play has found or made revealable.
/// What is said in the open (the hook, the places and their dressing and danger, each
/// character's part and guidance, what happens in a beat, what the dungeon master has said)
/// stays.
pub(super) fn open_side(asked: &Story) -> Story {
    let mut open = asked.clone();
    for hidden in [&mut open.truth, &mut open.culprit, &mut open.motive] {
        hidden.clear();
    }
    for character in &mut open.characters {
        character.secrets.clear();
    }
    for beat in &mut open.beats {
        beat.turns_on.clear();
        beat.exhibits.clear();
    }
    open.evidence.clear();
    open.items.clear();
    open.revealable = None;
    open.findings = Default::default();
    open.bonds.retain(|bond| bond.public);
    open.surprises
        .retain(|surprise| open.steering.is_surprise_sprung(&surprise.id));
    open
}
