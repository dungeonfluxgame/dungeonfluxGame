//! The game master's next move: kept only when everyone named is there; a served place is left
//! for the next of the story's places.

use serde_json::{Value, json};

use df_content::persona::PublicPersona;
use df_content::persona::backfill::NarrativeGuidance;

use super::fixtures::{ScriptedHost, scripted_host};
use super::handles::Handles;
use super::reveal::verdicts_schema;
use super::storage::write_persona;
use super::story::{
    AuthorView, HeldSecret, Revealable, Story, StoryCharacter, StoryError, read_story, story_path,
    with_ids, write_story,
};
use super::story_next::{
    Departure, JUDGE_ATTEMPTS, KNOWLEDGE_UNREAD, MAXIMUM_REFUSED_MOVES, MoveKind,
    NOT_A_PLAYERS_LOOK, NextMove, NextReply, NextRequest, PERSONA_STORY_NEXT, PLAYER,
    PLAYERS_OWN_GOAL, Pace, every_player_said, every_player_spoke, fewest_spoken, next_place,
    own_part, parse_next, party_found, read_knowledge, read_revealable, read_served,
    revealable_fact, still_judged, strikes, tell_only_who_is_here, told_aloud, turn_speakers,
};
use super::story_present::{
    Companion, PERSONA_STORY_STAND_IN, StandIn, StandInReply, StandInRequest,
};
use super::story_way::{PERSONA_STORY_PHASE, PhaseReply, PhaseRequest, PlayPhase};
use crate::dev_client::post_json;
use crate::dev_http::DevReply;

fn here() -> Vec<String> {
    ["person-1", "person-2", "person-3"]
        .map(str::to_owned)
        .to_vec()
}

fn places() -> Vec<String> {
    ["market", "inn", "graveyard"].map(str::to_owned).to_vec()
}

fn answer(speaker: &str, to: &str) -> Value {
    json!({"speaker": speaker, "to": to, "kind": "talk",
           "goal": "Ask the stranger where the bell was heard.", "end": false})
}

fn refused(answer: &Value) -> bool {
    matches!(
        parse_next(answer, (&here(), &here()), ("inn", &places()), false),
        Err(StoryError::MalformedAnswer { .. })
    )
}

#[test]
fn a_move_by_someone_there_to_someone_else_there_is_read() {
    let next = parse_next(
        &answer("person-1", "person-2"),
        (&here(), &here()),
        ("inn", &places()),
        false,
    )
    .unwrap();
    assert_eq!(next.speaker, "person-1");
    assert_eq!(next.move_to, None);
    assert!(!next.served);
}

#[test]
fn a_move_by_or_to_someone_not_there_is_refused() {
    assert!(refused(&answer("person-9", "person-2")));
    assert!(refused(&answer("person-1", "person-9")));
    assert!(
        refused(&answer("person-1", "person-1")),
        "nobody puts a move to themself"
    );
}

#[test]
fn when_a_player_must_move_nobody_else_may() {
    let players = ["person-1".to_owned()];
    let townsperson = answer("person-2", "person-1");
    assert!(matches!(
        parse_next(&townsperson, (&players, &here()), ("inn", &places()), false),
        Err(StoryError::MalformedAnswer { .. })
    ));
    let player = answer("person-1", "person-2");
    assert!(parse_next(&player, (&players, &here()), ("inn", &places()), false).is_ok());
}

/// A knowledge judge's verdict: which refusals hold, and its detail.
fn verdict((beyond, to_self, repeats, sets_off): (bool, bool, bool, bool), detail: Value) -> Value {
    json!({"beyond": beyond, "to_self": to_self, "repeats": repeats, "sets_off": sets_off,
           "detail": detail})
}

const STAYING: Departure<'static> = Departure::Staying;
const LEAVING: Departure<'static> = Departure::Leaving { to: "the inn" };

#[test]
fn a_goal_beyond_its_speakers_knowledge_comes_with_what_it_holds() {
    let fine = verdict((false, false, false, false), Value::Null);
    assert_eq!(read_knowledge(&fine, STAYING).unwrap(), None);
    let beyond = verdict((true, false, false, false), json!("the graveyard lights"));
    assert_eq!(
        read_knowledge(&beyond, STAYING).unwrap().as_deref(),
        Some("the goal holds what its speaker could not know yet: the graveyard lights")
    );
    let to_self = verdict((false, true, false, false), json!("the fruit seller"));
    assert_eq!(
        read_knowledge(&to_self, STAYING).unwrap().as_deref(),
        Some("the goal sends its speaker to themself: the fruit seller")
    );
    // A flag with no detail is still the judge's refusal, in the engine's own words (live run
    // 4: read as no answer, it was asked for a hundred times running).
    for detail in [Value::Null, json!("  ")] {
        let blank = verdict((true, false, false, false), detail);
        assert_eq!(
            read_knowledge(&blank, STAYING).unwrap().as_deref(),
            Some("the goal holds what its speaker could not know yet")
        );
    }
    assert!(read_knowledge(&json!({"beyond": false, "detail": null}), STAYING).is_err());
    let stays = verdict((false, false, false, false), Value::Null);
    assert_eq!(read_knowledge(&stays, STAYING).unwrap(), None);
    assert!(
        read_knowledge(&stays, LEAVING).unwrap().is_some(),
        "a served place is left"
    );
    let leaves = verdict((false, false, false, true), Value::Null);
    assert_eq!(read_knowledge(&leaves, LEAVING).unwrap(), None);
    assert!(
        read_knowledge(&leaves, STAYING).unwrap().is_some(),
        "a place is not left before it is served"
    );
    assert_eq!(
        read_knowledge(&leaves, Departure::Travelling).unwrap(),
        None,
        "on the way going on is neither asked nor refused"
    );
    assert_eq!(read_knowledge(&stays, Departure::Travelling).unwrap(), None);
    let repeats = verdict(
        (false, false, true, false),
        json!("the ruts were already followed"),
    );
    assert_eq!(
        read_knowledge(&repeats, STAYING).unwrap().as_deref(),
        Some("the goal repeats what was already asked or done: the ruts were already followed")
    );
}

#[test]
fn the_players_who_have_spoken_least_have_the_next_turn() {
    let recent = [
        "person-1: Who saw the lights?",
        "person-3: Only a rumour, sir.",
        "person-2: And the watch?",
        "person-1: When was it?",
    ]
    .map(str::to_owned);
    let speakers = here();
    let is_player = |id: &str| id != "person-3";
    assert_eq!(
        fewest_spoken(&recent, &speakers, &is_player),
        ["person-2".to_owned()],
        "the townsperson is no player, and person-1 spoke twice"
    );
    assert_eq!(
        fewest_spoken(&[], &speakers, &is_player),
        ["person-1".to_owned(), "person-2".to_owned()]
    );
}

/// Two players (`person-1`, `person-2`) and a townsperson (`person-3`).
fn turn(recent: &[&str], opening: bool, last: Option<&str>) -> Vec<String> {
    let recent: Vec<String> = recent.iter().map(|line| (*line).to_owned()).collect();
    turn_speakers(&here(), &recent, (opening, last), &|id: &str| {
        id != "person-3"
    })
}

#[test]
fn a_place_opens_with_whoever_is_there_and_then_the_players_take_turns() {
    assert_eq!(
        turn(&[], true, None),
        ["person-3"],
        "the townsperson sets the scene"
    );
    let opened = ["person-3: Mind the lanes after dark."];
    assert_eq!(
        turn(&opened, false, Some("person-3")),
        ["person-1", "person-2"],
        "after a townsperson, a player"
    );
    let one_spoke = ["person-3: Mind the lanes.", "person-1: Why?"];
    assert_eq!(
        turn(&one_spoke, false, Some("person-1")),
        ["person-2"],
        "the player behind has the turn, never the townsperson"
    );
    let level = ["person-1: Why?", "person-2: And when?"];
    assert_eq!(
        turn(&level, false, Some("person-2")),
        ["person-1", "person-3"],
        "with every player level, the last speaker waits and anyone else may move"
    );
}

#[test]
fn the_pace_judge_answers_true_or_false() {
    let pace = |served, struck| Pace { served, struck };
    assert_eq!(
        read_served(&json!({"why": "the clue is out", "served": true, "struck": false})).unwrap(),
        pace(true, false)
    );
    assert_eq!(
        read_served(&json!({"why": "the rival stepped out", "served": false, "struck": true}))
            .unwrap(),
        pace(false, true)
    );
    assert!(read_served(&json!({"why": "unsure", "served": true})).is_err());
    assert!(read_served(&json!({"why": "unsure"})).is_err());
}

#[test]
fn a_served_place_is_left_or_the_story_ends() {
    let here = (&here()[..], &here()[..]);
    let move_ = answer("person-1", "room");
    let staying = parse_next(&move_, here, ("inn", &places()), false).unwrap();
    assert_eq!((staying.move_to, staying.end), (None, false));
    let leaving = parse_next(&move_, here, ("inn", &places()), true).unwrap();
    assert_eq!(leaving.move_to.as_deref(), Some("graveyard"));
    assert!(!leaving.end);
    let ending = parse_next(&move_, here, ("graveyard", &places()), true).unwrap();
    assert_eq!((ending.move_to, ending.end), (None, true));
}

#[test]
fn the_next_place_follows_the_story_order() {
    assert_eq!(next_place("market", &places()).as_deref(), Some("inn"));
    assert_eq!(next_place("graveyard", &places()), None);
    assert_eq!(next_place("castle", &places()), None);
}

#[test]
fn a_place_waits_for_every_player_to_speak_there() {
    let is_player = |id: &str| id != "person-3";
    let everyone = self::here();
    let here = ["person-3: Welcome.", "person-1: A bed?"].map(str::to_owned);
    assert!(!every_player_spoke(
        &here,
        (&everyone, &everyone),
        &is_player
    ));
    let last = ["person-2".to_owned()];
    assert!(
        every_player_spoke(&here, (&everyone, &last), &is_player),
        "the one player yet to speak has this move"
    );
    let none: [String; 0] = [];
    assert!(!every_player_spoke(&none, (&everyone, &last), &is_player));
    let all = ["person-1: A bed?", "person-2: And work?"].map(str::to_owned);
    assert!(every_player_spoke(&all, (&everyone, &everyone), &is_player));
}

#[test]
fn a_place_is_left_once_every_player_has_had_their_turns() {
    let is_player = |id: &str| id != "person-3";
    let here = [
        "person-1: One.",
        "person-2: Two.",
        "person-1: Three.",
        "person-2: Four.",
    ]
    .map(str::to_owned);
    assert!(every_player_said(&here, &self::here(), &is_player, 2));
    assert!(!every_player_said(&here, &self::here(), &is_player, 3));
}

#[test]
fn a_person_is_said_by_the_look_their_job_gives() {
    use super::story_next::the_look;
    assert_eq!(
        the_look("Adventurer: a dark-haired woman in a green hood"),
        "the dark-haired woman in a green hood"
    );
    assert_eq!(the_look("an old scholar"), "the old scholar");
    assert_eq!(the_look("Torchbearer"), "Torchbearer");
}

/// A story whose seal was seen and worked out at the scriptorium and whose charter was only seen,
/// at the vault.
fn found_story() -> Story {
    let piece = |id: &str| {
        json!({"id": id, "what": format!("the {id}"), "planted_by": "rival",
               "flaw": format!("what the {id} gives away"),
               "up_close": format!("how the {id} looks")})
    };
    let finding = |piece: &str, place: &str| json!({"piece": piece, "place": place, "line": "x"});
    serde_json::from_value(json!({
        "title": "t", "hook": "h", "truth": "the truth", "culprit": "rival", "motive": "m",
        "scenes": [], "characters": [], "beats": [],
        "evidence": [piece("seal"), piece("charter"), piece("ledger")],
        "findings": {
            "seen": [finding("seal", "scriptorium"), finding("charter", "vault")],
            "worked_out": [finding("seal", "scriptorium")]
        }
    }))
    .unwrap()
}

#[test]
fn a_player_knows_what_the_party_found_anywhere_and_anyone_else_is_told_none() {
    let story = found_story();
    let player = party_found(&story, true);
    assert_eq!(
        player,
        json!({"seen": ["how the seal looks", "how the charter looks"],
               "worked_out": ["what the seal gives away"]}),
        "a goal citing a piece seen at an earlier place is in what its player could know"
    );
    let other = party_found(&story, false);
    assert_eq!(other, json!({"seen": [], "worked_out": []}));
    assert!(
        !player.to_string().contains("ledger"),
        "a piece nobody found is not known"
    );
}

#[test]
fn the_game_master_is_told_the_part_but_never_the_handle_of_someone_not_here() {
    let character = |id: &str, part: &str| {
        json!({"id": id, "name": format!("Name of {id}"), "new": false, "part": part,
               "role": "r", "guidance": {},
               "secrets": [{"id": "s", "text": "a secret", "known_by": ["rival"]}]})
    };
    let stored: Story = serde_json::from_value(json!({
        "title": "t", "hook": "h", "truth": "t", "culprit": "rival", "motive": "m",
        "scenes": [], "beats": [],
        "characters": [character("warrior", "player"), character("rival", "framer"),
                       character("witness", "witness")],
        "evidence": [{"id": "seal", "what": "the seal", "planted_by": "rival", "flaw": "f",
                      "up_close": "u"}]
    }))
    .unwrap();
    let handles = Handles::author(["warrior", "rival", "witness"]);
    let public = |id: &str| -> PublicPersona {
        serde_json::from_value(json!({
            "id": handles.shown(id), "display_name": "", "job": format!("Job: a look of {id}"),
            "personality": [], "speech_style": "", "backstory": ""
        }))
        .unwrap()
    };
    let mut view = AuthorView {
        asked: with_ids(stored.clone(), |id| handles.shown(id)),
        cast: vec![public("warrior"), public("rival"), public("witness")],
        present: vec![handles.shown("warrior"), handles.shown("witness")],
        names: Vec::new(),
        handles: handles.clone(),
        stored,
    };
    let recent = [
        "rival: You will find nothing here.".to_owned(),
        "warrior: Who are you?".to_owned(),
    ];
    let told = tell_only_who_is_here(&mut view, &recent);
    let facts = json!({"story": view.asked, "cast": view.cast, "recent": told});
    let (absent, warrior) = (handles.shown("rival"), handles.shown("warrior"));
    assert!(
        !facts.to_string().contains(&absent),
        "no handle of someone not here is offered: {facts}"
    );
    assert_eq!(
        told,
        [
            "not here: You will find nothing here.".to_owned(),
            format!("{warrior}: Who are you?")
        ]
    );
    let rival = &view.asked.characters[1];
    assert_eq!(
        (rival.id.as_str(), rival.part.as_str()),
        ("not here", "framer")
    );
    assert_eq!(view.asked.culprit, "not here");
    assert_eq!(
        view.asked.characters[0].id, warrior,
        "who is there keeps their handle"
    );
    assert_eq!(view.cast.len(), 2, "the cast holds only who is there");
}

#[test]
fn a_move_is_the_strike_only_when_the_danger_strikes_now_and_its_speaker_holds_it() {
    let strikers = ["person-2".to_owned()];
    assert!(strikes(true, &strikers, "person-2"));
    assert!(
        !strikes(true, &strikers, "person-1"),
        "a player's move is never the strike"
    );
    assert!(
        !strikes(false, &strikers, "person-2"),
        "the one the danger holds speaks before it strikes"
    );
    assert!(!strikes(true, &[], "person-2"));
}

#[test]
fn the_knowledge_judge_is_told_the_speakers_own_part_and_the_danger_of_the_culprit() {
    let character = |id: &str, part: &str, role: &str| {
        json!({"id": id, "name": format!("Name of {id}"), "new": false, "part": part,
               "role": role, "guidance": {}, "secrets": []})
    };
    let story: Story = serde_json::from_value(json!({
        "title": "t", "hook": "h", "truth": "t", "culprit": "person-2", "motive": "m",
        "scenes": [{"id": "vault", "place": "the vault", "dressing": [],
                    "danger": "The rival waits in the dark."}],
        "beats": [], "evidence": [],
        "characters": [character("person-1", "player", "Adventurer"),
                       character("person-2", "framer", "A rival sent to seize the charter")]
    }))
    .unwrap();
    assert_eq!(
        own_part(&story, "person-2", "vault"),
        json!({"part": "framer", "role": "A rival sent to seize the charter",
               "danger": "The rival waits in the dark."}),
        "the rival is told a goal naming the rival is his own"
    );
    assert_eq!(
        own_part(&story, "person-1", "vault"),
        json!({"part": "player", "role": "Adventurer", "danger": null})
    );
    assert_eq!(own_part(&story, "person-9", "vault"), Value::Null);
}

/// Live run 7: three opening moves were refused as asking after the bell and the reward the hook
/// had just read out to the square.
#[test]
fn the_knowledge_judge_is_told_the_hook_and_what_was_narrated_where_the_speaker_is() {
    let story: Story = serde_json::from_value(json!({
        "title": "t", "hook": "The bell is gone; the town pays for it back by dusk.",
        "truth": "t", "culprit": "person-2", "motive": "m",
        "scenes": [], "beats": [], "evidence": [], "characters": [],
        "narration": [{"place": "market", "line": "The square is hot at midday."},
                      {"place": "inn", "line": "The inn is dark."}]
    }))
    .unwrap();
    assert_eq!(
        told_aloud(&story, "market"),
        json!({"hook": "The bell is gone; the town pays for it back by dusk.",
               "narrated_here": ["The square is hot at midday."]})
    );
}

#[test]
fn the_revealable_judge_reads_one_verdict_per_secret_id_and_keeps_those_that_hold() {
    let ids = ["forged_charter", "old_debt"];
    assert_eq!(
        verdicts_schema(&ids)["properties"]["verdicts"]["items"]["properties"]["id"]["enum"],
        json!(ids),
        "the judge may name only the secrets asked about"
    );
    let answer = json!({"verdicts": [
        {"id": "forged_charter", "holds": true, "reason": "The forgery was worked out."},
        {"id": "old_debt", "holds": false, "reason": "Nothing of the debt was found."}
    ]});
    assert_eq!(
        read_revealable(&answer, &ids).unwrap(),
        vec!["forged_charter".to_owned()]
    );
    let stranger = json!({"verdicts": [
        {"id": "forged_charter", "holds": true, "reason": "Found."},
        {"id": "old_debt", "holds": true, "reason": "Found."},
        {"id": "ghost", "holds": true, "reason": "?"}
    ]});
    assert!(read_revealable(&stranger, &ids).is_err());
    let missing = json!({"verdicts": [
        {"id": "forged_charter", "holds": true, "reason": "Found."}
    ]});
    assert!(
        read_revealable(&missing, &ids).is_err(),
        "every secret gets a verdict"
    );
}

fn rivals_secret() -> Vec<HeldSecret> {
    vec![HeldSecret {
        holder: "rival".to_owned(),
        secret: "forged_charter".to_owned(),
    }]
}

#[test]
fn the_revealable_fact_appears_only_once_the_danger_has_struck() {
    let handles = Handles::author(["pip", "rival"]);
    let held = rivals_secret();
    assert_eq!(revealable_fact(false, &held, &handles), Value::Null);
    assert_eq!(
        revealable_fact(true, &held, &handles),
        json!([{"holder": "person-2", "secret": "forged_charter"}]),
        "the holder is told by handle"
    );
}

#[test]
fn a_kept_revealable_judgement_stands_until_the_findings_change() {
    let kept = Revealable {
        place: "vault".to_owned(),
        findings: 4,
        secrets: rivals_secret(),
    };
    assert_eq!(
        still_judged(Some(&kept), "vault", 4),
        Some(rivals_secret().as_slice())
    );
    assert!(still_judged(Some(&kept), "vault", 5).is_none());
    assert!(still_judged(Some(&kept), "inn", 4).is_none());
    assert!(still_judged(None, "vault", 4).is_none());
}

#[test]
fn a_move_says_its_kind_from_a_closed_list() {
    for kind in MoveKind::ALL {
        assert_eq!(serde_json::to_value(kind).unwrap(), json!(kind.key()));
    }
    let examining: Vec<&str> = MoveKind::ALL
        .into_iter()
        .filter(|kind| kind.examines())
        .map(MoveKind::key)
        .collect();
    assert_eq!(examining, ["look", "work_out"]);
    let with_kind = |kind: Value| {
        let mut answer = answer("person-1", "room");
        answer["kind"] = kind;
        answer
    };
    let look = with_kind(json!("look"));
    let next = parse_next(&look, (&here(), &here()), ("inn", &places()), false).unwrap();
    assert_eq!(next.kind, Some(MoveKind::Look));
    assert_eq!(MoveKind::offered(false), MoveKind::ALL);
    assert_eq!(MoveKind::offered(true), [MoveKind::Talk, MoveKind::Act]);
    assert!(refused(&with_kind(json!("examine"))));
    assert!(refused(&with_kind(Value::Null)));
}

/// A host whose stored story is played at a library, where a record is on show, by `player` and
/// a clerk who is no player, each with a persona; its text backend answers `answers` in order.
async fn library_host(player: &str, answers: Vec<Value>) -> ScriptedHost {
    let host = scripted_host(answers).await;
    let mut story: Story = serde_json::from_value(json!({
        "title": "The Seal", "hook": "h", "truth": "t", "culprit": "rival", "motive": "m",
        "scenes": [
            {"id": "library", "place": "the library", "dressing": [], "danger": ""},
            {"id": "vault", "place": "the vault", "dressing": [], "danger": ""}
        ],
        "characters": [],
        "beats": [{"id": "beat_library", "scene": "library", "happens": "", "turns_on": "",
                   "exhibits": ["record"]}],
        "evidence": [{"id": "record", "what": "the record", "planted_by": "rival",
                      "flaw": "what the record gives away",
                      "up_close": "how the record looks"}]
    }))
    .unwrap();
    for (id, part) in [(player, PLAYER), ("clerk", "witness")] {
        let persona = serde_json::from_value(json!({
            "schema": 1, "id": id, "display_name": "Someone", "job": "A reader at the library",
            "personality": ["quiet"], "fears": ["fire"], "backstory": "Reads here.",
            "private_backstory": "Keeps to themself."
        }))
        .unwrap();
        write_persona(&host.directory(), &persona).unwrap();
        story.characters.push(StoryCharacter {
            id: id.to_owned(),
            name: String::new(),
            new: false,
            part: part.to_owned(),
            role: String::new(),
            look: String::new(),
            guidance: NarrativeGuidance::default(),
            backstory: Default::default(),
            secrets: Vec::new(),
        });
    }
    host.running.write_asset("persona/story.json", "{}");
    write_story(&story_path(&host.running.state), &story).unwrap();
    host
}

/// The move that opens the library (the clerk's: someone already there opens a place).
async fn opening_move(host: &ScriptedHost, player: &str) -> NextMove {
    next_move(host, player, &[]).await
}

/// The next move at the library: the one that opens it when nothing was `said`, else the move
/// after the clerk's.
async fn next_move(host: &ScriptedHost, player: &str, said: &[&str]) -> NextMove {
    move_after(host, player, said, "clerk").await
}

/// The next move at the library after `after`'s (the one that opens it when nothing was `said`).
async fn move_after(host: &ScriptedHost, player: &str, said: &[&str], after: &str) -> NextMove {
    let reply = move_among(host, &[player, "clerk"], said, after).await;
    let DevReply::Done { value } = reply else {
        panic!("next: {reply:?}");
    };
    value
}

/// The host's answer on the next move at the library after `after`'s, with `present` there.
async fn move_among(
    host: &ScriptedHost,
    present: &[&str],
    said: &[&str],
    after: &str,
) -> NextReply {
    let request = NextRequest {
        place: "library".to_owned(),
        present: present.iter().map(|id| (*id).to_owned()).collect(),
        recent: said.iter().map(|line| (*line).to_owned()).collect(),
        arrived: 0,
        opening: said.is_empty(),
        after: (!said.is_empty()).then(|| after.to_owned()),
        unplayed: None,
        model: None,
    };
    post_json(host.port, PERSONA_STORY_NEXT, &request)
        .await
        .unwrap()
}

/// The clerk's move of `kind`, as the game master answers it (the clerk is `person-2`).
fn clerks_move(kind: &str, goal: &str) -> Value {
    json!({"speaker": "person-2", "to": "room", "kind": kind, "goal": goal, "end": false})
}

/// The names judge finding no name and the knowledge judge finding nothing against the goal.
fn goal_stands() -> [Value; 2] {
    [
        json!({"naming": []}),
        verdict((false, false, false, false), Value::Null),
    ]
}

/// Live run 2 of a lobby story: told in words that the evidence is the players', the storyteller
/// still sent the elf and the fruit seller to examine the charge, the ledger and the cloak.
#[tokio::test]
async fn in_a_story_played_from_seats_a_look_by_someone_who_is_no_player_is_asked_again() {
    let player = crate::seat::scenario::persona_of(3);
    let look = clerks_move(
        "look",
        "Look closely at the record and say aloud what you see.",
    );
    let talk = clerks_move("talk", "Greet the newcomers and ask what brings them here.");
    let [no_name, known] = goal_stands();
    let host = library_host(&player, vec![look, talk, no_name, known]).await;

    let next = opening_move(&host, &player).await;

    assert_eq!(
        (next.speaker.as_str(), next.kind),
        ("clerk", Some(MoveKind::Talk))
    );
    assert_eq!(next.refused.len(), 1, "{:?}", next.refused);
    assert!(
        next.refused[0].contains(NOT_A_PLAYERS_LOOK),
        "{:?}",
        next.refused
    );
    assert_eq!(host.calls(), 4, "the refused look reached no judge");
    // The clerk's move is asked with nothing to look at in front of it: no fact a close look
    // serves, the instruction of someone who is no player, and no kind that examines.
    let asked = host.facts_of(0);
    assert_eq!(asked["players_at_table"], true);
    for only_a_look in ["unseen_here", "seen", "worked_out"] {
        assert!(asked.get(only_a_look).is_none(), "{only_a_look}: {asked}");
    }
    let instruction = host.instructions_of(0);
    assert!(
        instruction.contains("made by someone who is no player")
            && !instruction.contains("unseen_here"),
        "{instruction}"
    );
    assert!(asked["previous_refusal"].is_null());
    let told = host.facts_of(1)["previous_refusal"].to_string();
    assert!(
        told.contains(NOT_A_PLAYERS_LOOK) && told.contains("person-2"),
        "{told}"
    );
    let kinds = host.asked.lock().unwrap()[0].output_schema["properties"]["kind"]["enum"].clone();
    assert_eq!(kinds, json!(["talk", "act"]));
    let lines = host.persona_lines();
    let retried = format!("PERSONA story_next_retried place=library why=\"{NOT_A_PLAYERS_LOOK}\"");
    assert!(lines.contains(&retried), "{lines:?}");
    assert!(
        lines.iter().any(|line| {
            line.starts_with("PERSONA story_next place=library ") && line.contains(" kind=talk ")
        }),
        "{lines:?}"
    );
}

#[tokio::test]
async fn in_a_story_with_no_seats_anyone_may_look() {
    let look = clerks_move(
        "look",
        "Look closely at the record and say aloud what you see.",
    );
    let [no_name, known] = goal_stands();
    let host = library_host("warrior", vec![look, no_name, known]).await;

    let next = opening_move(&host, "warrior").await;

    assert_eq!(
        (next.speaker.as_str(), next.kind),
        ("clerk", Some(MoveKind::Look))
    );
    assert!(next.refused.is_empty(), "{:?}", next.refused);
    assert_eq!(host.calls(), 3);
    // The game master is asked as before: every fact, the players' instruction, every kind.
    let asked = host.facts_of(0);
    assert_eq!(asked["players_at_table"], false);
    assert_eq!(asked["unseen_here"], json!(["how the record looks"]));
    assert!(host.instructions_of(0).contains("unseen_here"));
    let kinds = host.asked.lock().unwrap()[0].output_schema["properties"]["kind"]["enum"].clone();
    assert_eq!(kinds, json!(["talk", "act", "look", "work_out", "set_off"]));
}

/// Live run 3: the game master answered the move that opens a place with a townsperson's look 26
/// times running, eight minutes in which no phone was asked. Live run 4: about 95 moves of
/// townsfolk refused in a row for other reasons, 1,160 s. Whatever the reasons, three refusals
/// in a row hand the move to a seated player.
#[tokio::test]
async fn at_a_seated_table_three_refused_moves_running_hand_the_move_to_a_player() {
    assert_eq!(MAXIMUM_REFUSED_MOVES, 3);
    let player = crate::seat::scenario::persona_of(3);
    let look = || {
        clerks_move(
            "look",
            "Look closely at the record and say aloud what you see.",
        )
    };
    // Refused for another reason, by the knowledge judge: the goal repeats what was done.
    let again = [
        clerks_move("talk", "Tell the newcomers again what the reeve wrote."),
        json!({"naming": []}),
        verdict((false, false, true, false), Value::Null),
    ];
    // A fourth answer of the game master is scripted, and never asked for.
    let answers = [vec![look()], again.to_vec(), vec![look(), look()]].concat();
    let host = library_host(&player, answers).await;

    let next = opening_move(&host, &player).await;

    assert_eq!(host.calls(), 5, "the game master is asked no fourth time");
    assert_eq!((next.speaker.as_str(), next.kind), (player.as_str(), None));
    assert_eq!(
        (next.to.as_str(), next.goal.as_str()),
        ("room", PLAYERS_OWN_GOAL)
    );
    assert_eq!(next.refused.len(), 3, "{:?}", next.refused);
    let lines = host.persona_lines();
    let handed = format!(
        "PERSONA story_next_handed place=library to={player} after_refusals=3 why=refused_moves"
    );
    assert!(lines.contains(&handed), "{lines:?}");
    let retried = lines
        .iter()
        .filter(|line| line.starts_with("PERSONA story_next_retried "))
        .count();
    assert_eq!(
        retried, 2,
        "the third refusal is not asked again: {lines:?}"
    );
    assert!(
        lines.iter().any(|line| {
            line.starts_with("PERSONA story_next place=library ") && line.contains(" kind=- ")
        }),
        "{lines:?}"
    );
}

/// Live run 4: the game master planned the townsfolk's moves around secrets and clues nobody had
/// raised, and the knowledge judge refused about 50 of them in a row. The move of someone who is
/// no player is asked for without the story's hidden side.
#[tokio::test]
async fn at_a_seated_table_a_townspersons_move_is_asked_for_without_the_hidden_side() {
    let player = crate::seat::scenario::persona_of(3);
    let answers = [
        vec![clerks_move("talk", "Greet whoever comes in.")],
        goal_stands().to_vec(),
    ]
    .concat();
    let host = library_host(&player, answers).await;

    let next = opening_move(&host, &player).await;

    assert_eq!(next.speaker, "clerk");
    let story = &host.facts_of(0)["story"];
    assert_eq!(
        (&story["truth"], &story["culprit"], &story["motive"]),
        (&json!(""), &json!(""), &json!(""))
    );
    assert_eq!(story["evidence"], json!([]));
    assert_eq!(story["beats"][0]["exhibits"], json!([]));
    assert_eq!(story["hook"], json!("h"), "what is said in the open stays");
    assert!(
        host.instructions_of(0)
            .contains("nobody has raised in recent")
    );
}

/// A line the reveal judge refused leaves its move unplayed: the game master is asked for
/// another, told the goal nobody could play.
#[tokio::test]
async fn a_goal_its_speaker_could_not_play_is_told_as_a_refusal_of_the_next_ask() {
    let player = crate::seat::scenario::persona_of(3);
    let answers = [
        vec![clerks_move("talk", "Greet whoever comes in.")],
        goal_stands().to_vec(),
    ]
    .concat();
    let host = library_host(&player, answers).await;
    let request = NextRequest {
        place: "library".to_owned(),
        present: vec![player.clone(), "clerk".to_owned()],
        recent: Vec::new(),
        arrived: 0,
        opening: true,
        after: None,
        unplayed: Some("Tell the newcomers who took the seal.".to_owned()),
        model: None,
    };

    let reply: NextReply = post_json(host.port, PERSONA_STORY_NEXT, &request)
        .await
        .unwrap();

    let DevReply::Done { value: next } = reply else {
        panic!("next: {reply:?}");
    };
    assert_eq!(next.goal, "Greet whoever comes in.");
    let told = host.facts_of(0)["previous_refusal"].clone();
    let told = told.as_str().unwrap();
    assert!(
        told.contains("Tell the newcomers who took the seal."),
        "{told}"
    );
    assert!(told.contains("choose another move"), "{told}");
}

/// Live run 6: the ferryman was given the same answer to make five times, and at the tower the
/// wizard answered what the captain had been asked in the square.
#[tokio::test]
async fn an_answer_already_given_is_refused_as_a_repeat_and_what_was_said_elsewhere_is_earlier() {
    let player = crate::seat::scenario::persona_of(3);
    let not_served = json!({"why": "nothing asked yet", "served": false, "struck": false});
    let again = clerks_move("talk", "Answer where the old records are kept.");
    let other = clerks_move("talk", "Warn them the vault is locked at dusk.");
    let [no_name, known] = goal_stands();
    let repeats = verdict(
        (false, false, true, false),
        json!("they already answered where the records are"),
    );
    let answers = vec![
        not_served,
        again,
        no_name.clone(),
        repeats,
        other,
        no_name,
        known,
    ];
    let host = library_host(&player, answers).await;
    let request = NextRequest {
        place: "library".to_owned(),
        present: vec![player.clone(), "clerk".to_owned()],
        recent: vec![
            "clerk: Who took the seal from the square?".to_owned(),
            format!("{player}: Where are the old records?"),
            "clerk: In the vault.".to_owned(),
            format!("{player}: Thank you."),
        ],
        arrived: 1,
        opening: false,
        after: Some(player.clone()),
        unplayed: None,
        model: None,
    };

    let reply: NextReply = post_json(host.port, PERSONA_STORY_NEXT, &request)
        .await
        .unwrap();

    let DevReply::Done { value: next } = reply else {
        panic!("next: {reply:?}");
    };
    assert_eq!(next.goal, "Warn them the vault is locked at dusk.");
    // The game master is told what was said here apart from what was said before.
    let asked = host.facts_of(1);
    assert_eq!(asked["earlier"].as_array().unwrap().len(), 1);
    assert_eq!(asked["recent"].as_array().unwrap().len(), 3);
    assert!(
        host.instructions_of(1)
            .contains("it is closed, and no move answers it again")
    );
    // The knowledge judge is told what the speaker already said here.
    let knows = &host.facts_of(3)["knows"];
    assert_eq!(knows["own_said"], json!(["In the vault."]));
    assert_eq!(knows["said_here"].as_array().unwrap().len(), 3);
    assert_eq!(knows["said"].as_array().unwrap().len(), 4);
    assert!(host.instructions_of(3).contains("own_said"));
    let told = host.facts_of(4)["previous_refusal"].clone();
    assert!(
        told.as_str()
            .unwrap()
            .contains("the goal repeats what was already asked or done"),
        "{told}"
    );
}

/// Live run 2: before each ask of a seat the game master wrote a goal nobody plays, and two
/// judges read it (three model calls, 67 s before the first ask).
#[tokio::test]
async fn at_a_seated_table_a_players_turn_asks_the_game_master_for_no_goal() {
    let player = crate::seat::scenario::persona_of(3);
    let not_served = json!({"why": "nothing asked yet", "served": false, "struck": false});
    let host = library_host(&player, vec![not_served]).await;

    let next = next_move(&host, &player, &["clerk: Mind the wet floor."]).await;

    assert_eq!(host.calls(), 1, "the pace judge alone is asked");
    assert_eq!((next.speaker.as_str(), next.kind), (player.as_str(), None));
    assert_eq!(
        (next.served, &next.move_to, next.end),
        (false, &None, false)
    );
    let handed = format!(
        "PERSONA story_next_handed place=library to={player} after_refusals=0 why=players_turn"
    );
    assert!(host.persona_lines().contains(&handed));
}

/// Live run 4: the knowledge judge flagged one goal with no detail, which read as no answer,
/// and was asked the same question a hundred times running (351 s of one townsperson's move).
#[tokio::test]
async fn a_knowledge_flag_with_no_detail_refuses_the_move_which_is_asked_again() {
    let player = crate::seat::scenario::persona_of(3);
    let talk = || clerks_move("talk", "Tell the newcomers again what the reeve wrote.");
    let no_name = || json!({"naming": []});
    let repeats = || verdict((false, false, true, false), Value::Null);
    let mut answers = Vec::new();
    for _ in 0..2 {
        answers.extend([talk(), no_name(), repeats()]);
    }
    let greet = clerks_move("talk", "Greet the newcomers and ask what brings them here.");
    answers.extend([
        greet,
        no_name(),
        verdict((false, false, false, false), Value::Null),
    ]);
    let host = library_host(&player, answers).await;

    let next = opening_move(&host, &player).await;

    // Each refused move cost one ask of each judge: the knowledge judge is never asked twice
    // about one goal.
    assert_eq!(host.calls(), 9);
    let reason = "the goal repeats what was already asked or done";
    assert_eq!(next.refused.len(), 2, "{:?}", next.refused);
    assert!(
        next.refused.iter().all(|why| why.ends_with(reason)),
        "{:?}",
        next.refused
    );
    assert_eq!(
        next.goal,
        "Greet the newcomers and ask what brings them here."
    );
    let lines = host.persona_lines();
    let retried = format!("PERSONA story_next_retried place=library why=\"{reason}\"");
    assert_eq!(
        lines.iter().filter(|line| **line == retried).count(),
        2,
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|line| line.contains("judge_gave_up")),
        "{lines:?}"
    );
    // The game master is asked again with why.
    let told = host.facts_of(3)["previous_refusal"].to_string();
    assert!(told.contains(reason), "{told}");
}

/// A judge whose answer does not read is asked a bounded number of times, told why each time,
/// and then gives no reading: the knowledge judge's goal is refused and the move asked again.
#[tokio::test]
async fn a_judge_whose_answer_never_reads_is_asked_three_times_and_gives_up() {
    assert_eq!(JUDGE_ATTEMPTS, 3);
    let player = crate::seat::scenario::persona_of(3);
    let talk = clerks_move("talk", "Tell the newcomers what the reeve wrote.");
    let greet = clerks_move("talk", "Greet the newcomers and ask what brings them here.");
    let no_name = || json!({"naming": []});
    // Not the judge's schema: a flag that is no boolean.
    let unreadable = || json!({"beyond": "perhaps"});
    let answers = vec![
        talk,
        no_name(),
        unreadable(),
        unreadable(),
        unreadable(),
        greet,
        no_name(),
        verdict((false, false, false, false), Value::Null),
    ];
    let host = library_host(&player, answers).await;

    let next = opening_move(&host, &player).await;

    assert_eq!(host.calls(), 8, "the judge is asked three times, no more");
    assert_eq!(next.refused.len(), 1, "{:?}", next.refused);
    assert!(
        next.refused[0].ends_with(KNOWLEDGE_UNREAD),
        "{:?}",
        next.refused
    );
    assert_eq!(
        next.goal,
        "Greet the newcomers and ask what brings them here."
    );
    // The same question is never asked twice as it was: the second and third carry why.
    assert!(host.facts_of(2)["previous_refusal"].is_null());
    for again in [3, 4] {
        let told = host.facts_of(again);
        assert_eq!(told["goal"], host.facts_of(2)["goal"]);
        assert!(told["previous_refusal"].is_string(), "{told}");
    }
    let lines = host.persona_lines();
    let gave_up = "PERSONA judge_gave_up operation=story_knowledge after=3".to_owned();
    assert_eq!(
        lines.iter().filter(|line| **line == gave_up).count(),
        1,
        "{lines:?}"
    );
    let retried = format!("PERSONA story_next_retried place=library why=\"{KNOWLEDGE_UNREAD}\"");
    assert!(lines.contains(&retried), "{lines:?}");
}

/// The names judge has the same bound: with no reading the goal stands as naming nobody.
#[tokio::test]
async fn a_names_judge_whose_answer_never_reads_is_asked_three_times_and_names_nobody() {
    let player = crate::seat::scenario::persona_of(3);
    let greet = clerks_move("talk", "Greet the newcomers and ask what brings them here.");
    // An index that is no text.
    let stray = || json!({"naming": [{"index": 7, "name": "Oda"}]});
    let known = verdict((false, false, false, false), Value::Null);
    let host = library_host(&player, vec![greet, stray(), stray(), stray(), known]).await;

    let next = opening_move(&host, &player).await;

    assert_eq!(host.calls(), 5);
    assert!(next.refused.is_empty(), "{:?}", next.refused);
    assert!(host.facts_of(1)["previous_refusal"].is_null());
    assert!(host.facts_of(3)["previous_refusal"].is_string());
    let gave_up = "PERSONA judge_gave_up operation=story_names after=3".to_owned();
    assert!(host.persona_lines().contains(&gave_up));
}

/// Where play is after the phase route is told whether a player set off.
async fn phase_after(host: &ScriptedHost, player: &str, set_off: bool) -> Option<PlayPhase> {
    phase_among(host, &[player, "clerk"], set_off).await
}

/// Where play is after `persona story phase` with `present` there.
async fn phase_among(host: &ScriptedHost, present: &[&str], set_off: bool) -> Option<PlayPhase> {
    let request = PhaseRequest {
        present: present.iter().map(|id| (*id).to_owned()).collect(),
        recent: Vec::new(),
        arrived: 0,
        set_off,
        model: None,
    };
    let reply: PhaseReply = post_json(host.port, PERSONA_STORY_PHASE, &request)
        .await
        .unwrap();
    let DevReply::Done { value } = reply else {
        panic!("phase: {reply:?}");
    };
    value.phase
}

/// Live run 4: the market was judged served, the game master was refused twice for a goal that
/// stayed, and then the captain led the party off with the ledger still unread.
#[tokio::test]
async fn at_a_seated_table_a_served_place_is_left_only_when_a_player_sets_off() {
    let player = crate::seat::scenario::persona_of(3);
    let talk = clerks_move("talk", "Tell the newcomers where the old records are kept.");
    let [no_name, known] = goal_stands();
    // As the party leaves, the company judge says nobody goes with it.
    let nobody = json!({"why": "Nobody was asked along.", "comes_along": []});
    let host = library_host(&player, vec![talk, no_name, known, nobody]).await;
    let at_library = Some(PlayPhase::Place {
        place: "library".to_owned(),
    });
    // The player has had their turns here: the place is served.
    let line = |who: &str, said: &str| format!("{who}: {said}");
    let mut said = Vec::new();
    for turn in ["one", "two", "three"] {
        said.push(line("clerk", turn));
        said.push(line(&player, turn));
    }
    let said: Vec<&str> = said.iter().map(String::as_str).collect();

    // The clerk's move comes round: it is asked as at a place that is not left, and leads nowhere.
    let clerks = move_after(&host, &player, &said, &player).await;
    assert_eq!(host.calls(), 3);
    assert_eq!(clerks.speaker, "clerk");
    assert_eq!((clerks.served, &clerks.move_to), (true, &None));
    assert_eq!(host.facts_of(0)["served"], false);
    assert_eq!(phase_after(&host, &player, false).await, at_library);

    // The player's own move says the place is served and leaves nothing by itself: the phone
    // offers the way on, and the player may keep looking.
    let mut after_clerk = said.clone();
    after_clerk.push("clerk: The old records are in the vault.");
    let own = move_after(&host, &player, &after_clerk, "clerk").await;
    assert_eq!(host.calls(), 3, "a place kept served is not judged again");
    assert_eq!((own.speaker.as_str(), own.kind), (player.as_str(), None));
    assert_eq!((own.served, &own.move_to), (true, &None));
    assert_eq!(phase_after(&host, &player, false).await, at_library);

    // A player's move read as setting off leaves it.
    let left = phase_after(&host, &player, true).await;
    assert_eq!(
        left,
        Some(PlayPhase::Place {
            place: "vault".to_owned()
        })
    );
    let lines = host.persona_lines();
    for line in [
        "PERSONA story_served place=library way_on=open",
        "PERSONA story_set_off place=library to=vault left=true",
    ] {
        assert!(lines.contains(&line.to_owned()), "{line}: {lines:?}");
    }
    assert_eq!(
        host.calls(),
        4,
        "the company judge is asked once at the set-off"
    );
    assert!(lines.iter().any(|line| {
        line.starts_with("PERSONA story_company place=library to=vault with=- duration_ms=")
    }));
}

/// Live run 6 (follow-up 20): only the last place's danger ever struck, so the dangers of the
/// places before it were never put to the party.
#[tokio::test]
async fn at_a_seated_table_a_middle_places_danger_is_put_to_a_player_once_with_the_way_on_open() {
    let player = crate::seat::scenario::persona_of(3);
    let talk = clerks_move("talk", "Ask the newcomers what they make of the smoke.");
    let [no_name, known] = goal_stands();
    let nobody = json!({"why": "Nobody was asked along.", "comes_along": []});
    let host = library_host(&player, vec![talk, no_name, known, nobody]).await;
    let path = story_path(&host.running.state);
    let mut story = read_story(&path).unwrap();
    story.scenes[0].danger = "Smoke creeps under the stacks.".to_owned();
    write_story(&path, &story).unwrap();
    // The player has had their turns here: the place is served.
    let line = |who: &str, said: &str| format!("{who}: {said}");
    let mut said = Vec::new();
    for turn in ["one", "two", "three"] {
        said.push(line("clerk", turn));
        said.push(line(&player, turn));
    }
    let said: Vec<&str> = said.iter().map(String::as_str).collect();

    // As the place gives what it has its danger comes: the move is the player's own, with the
    // way on open, and nobody is asked for a goal.
    let danger = move_after(&host, &player, &said, &player).await;
    assert_eq!(host.calls(), 0);
    assert!(danger.danger);
    assert_eq!(
        (danger.speaker.as_str(), danger.kind),
        (player.as_str(), None)
    );
    assert_eq!((danger.served, &danger.move_to), (true, &None));
    assert!(
        read_story(&path)
            .unwrap()
            .struck
            .contains(&"library".to_owned())
    );

    // Once: the next move is the clerk's, as at any served place, and a player still sets off.
    let clerks = move_after(&host, &player, &said, &player).await;
    assert_eq!((clerks.speaker.as_str(), clerks.danger), ("clerk", false));
    assert_eq!(clerks.served, true);
    assert_eq!(
        phase_after(&host, &player, true).await,
        Some(PlayPhase::Place {
            place: "vault".to_owned()
        })
    );
    let lines = host.persona_lines();
    let put = format!("PERSONA story_danger place=library to={player} way_on=open");
    assert_eq!(
        lines.iter().filter(|line| **line == put).count(),
        1,
        "{lines:?}"
    );
}

/// The next move at `place` with only `present` in the shown picture.
async fn move_at(host: &ScriptedHost, place: &str, present: &[&str]) -> NextReply {
    let request = NextRequest {
        place: place.to_owned(),
        present: present.iter().map(|id| (*id).to_owned()).collect(),
        recent: Vec::new(),
        arrived: 0,
        opening: true,
        after: None,
        unplayed: None,
        model: None,
    };
    post_json(host.port, PERSONA_STORY_NEXT, &request)
        .await
        .unwrap()
}

/// Live run 6 (follow-up 9): people who agreed to come along were not at the next place.
#[tokio::test]
async fn who_agrees_to_come_along_is_present_at_the_next_place() {
    let player = crate::seat::scenario::persona_of(3);
    let comes = json!({"why": "The clerk said they would come.", "comes_along": ["person-2"]});
    let talk = clerks_move("talk", "Tell them what the vault door is like.");
    let [no_name, known] = goal_stands();
    let host = library_host(&player, vec![comes, talk, no_name, known]).await;
    let path = story_path(&host.running.state);
    let mut story = super::story::read_story(&path).unwrap();
    story.served.push("library".to_owned());
    story.phase = Some(PlayPhase::Place {
        place: "library".to_owned(),
    });
    write_story(&path, &story).unwrap();

    // The party sets off with the clerk in the library's picture: the judge is told who could
    // come and what was said there, under handles.
    let request = PhaseRequest {
        present: vec![player.clone(), "clerk".to_owned()],
        recent: vec![
            format!("{player}: Come with me to the vault."),
            "clerk: I will come.".to_owned(),
        ],
        arrived: 0,
        set_off: true,
        model: None,
    };
    let reply: PhaseReply = post_json(host.port, PERSONA_STORY_PHASE, &request)
        .await
        .unwrap();
    assert!(matches!(reply, DevReply::Done { .. }), "{reply:?}");
    let facts = host.facts_of(0);
    assert_eq!(facts["candidates"], json!(["person-2"]));
    assert_eq!(
        facts["said_here"],
        json!([
            "person-1: Come with me to the vault.",
            "person-2: I will come."
        ])
    );
    assert_eq!(
        (&facts["place"], &facts["next_place"]),
        (&json!("library"), &json!("vault"))
    );
    let kept = super::story::read_story(&path).unwrap();
    assert_eq!(
        kept.company.companions,
        [Companion {
            id: "clerk".to_owned(),
            from: "library".to_owned()
        }]
    );
    assert_eq!(
        super::story::present_beyond_picture(&host.running.state).await,
        ["clerk", player.as_str()]
    );

    // At the vault the picture holds the player alone: the clerk is there all the same, and
    // opens the place.
    let reply = move_at(&host, "vault", &[&player]).await;
    let DevReply::Done { value: opens } = reply else {
        panic!("next: {reply:?}");
    };
    assert_eq!(opens.speaker, "clerk");
    let lines = host.persona_lines();
    let joined = "PERSONA story_companion id=clerk from=library to=vault joined=true";
    assert!(lines.contains(&joined.to_owned()), "{lines:?}");
    // The company is the host's record: no question is told it under ids.
    assert_eq!(
        host.facts_of(1)["story"]["company"]["companions"],
        json!([])
    );
}

/// Live run 6b: the first plate could not be painted (`usage_limited`) and the story did not
/// start. A place with no plate plays on the stand-in picture, with who is there kept by the
/// host.
#[tokio::test]
async fn a_place_whose_plate_cannot_be_made_plays_on_the_stand_in_with_its_people_there() {
    let player = crate::seat::scenario::persona_of(3);
    let talk = clerks_move("talk", "Greet whoever has come in.");
    let [no_name, known] = goal_stands();
    let host = library_host(&player, vec![talk, no_name, known]).await;
    let stand_in = |place: &str, cause: &str, present: &[&str]| StandInRequest {
        place: place.to_owned(),
        cause: cause.to_owned(),
        present: present.iter().map(|id| (*id).to_owned()).collect(),
    };
    // A place or a person the story does not have, or a cause that is no key, is refused.
    for refused in [
        stand_in("cellar", "usage_limited", &[&player]),
        stand_in("library", "usage_limited", &["stranger"]),
        stand_in("library", "usage limited!", &[&player]),
    ] {
        let reply: StandInReply = post_json(host.port, PERSONA_STORY_STAND_IN, &refused)
            .await
            .unwrap();
        assert!(matches!(reply, DevReply::Rejected { .. }), "{reply:?}");
    }
    let request = stand_in("library", "usage_limited", &[&player, "clerk"]);
    let reply: StandInReply = post_json(host.port, PERSONA_STORY_STAND_IN, &request)
        .await
        .unwrap();
    let DevReply::Done { value: stood } = reply else {
        panic!("stand-in: {reply:?}");
    };
    assert_eq!(stood.stand_in, crate::narrative::OPENING_BACKDROP);
    let kept = super::story::read_story(&story_path(&host.running.state)).unwrap();
    assert_eq!(
        kept.company.stand_in,
        Some(StandIn {
            place: "library".to_owned(),
            picture: crate::narrative::OPENING_BACKDROP.to_owned(),
            present: vec![player.clone(), "clerk".to_owned()],
        })
    );
    let line = format!(
        "PERSONA story_plate_missing place=library cause=usage_limited stand_in={} shown={}",
        crate::narrative::OPENING_BACKDROP,
        stood.shown
    );
    assert!(host.persona_lines().contains(&line), "{line}");

    // The stand-in shows nobody: the place plays with who the host keeps there.
    let reply = move_at(&host, "library", &[]).await;
    let DevReply::Done { value: opens } = reply else {
        panic!("next: {reply:?}");
    };
    assert_eq!(opens.speaker, "clerk");
}

/// Live run 4: each of a way's three stages cost a player ask and two to three minutes, the
/// phone offered the market's people to talk to there, and nothing was at stake on any stage.
#[tokio::test]
async fn at_a_seated_table_a_way_costs_one_ask_and_the_party_travels_alone() {
    let player = crate::seat::scenario::persona_of(3);
    let host = library_host(&player, Vec::new()).await;
    let path = story_path(&host.running.state);
    let mut story = super::story::read_story(&path).unwrap();
    story.ways = serde_json::from_value(json!([{
        "from": "library", "to": "vault",
        "stages": [
            {"id": "lane", "sight": "a narrow lane", "worth_a_look": "an old iron hook"},
            {"id": "stair", "sight": "a worn stair"}
        ]
    }]))
    .unwrap();
    let on_the_way = |stage: usize, moves: usize| PlayPhase::Way {
        from: "library".to_owned(),
        to: "vault".to_owned(),
        stage,
        moves,
    };
    story.phase = Some(on_the_way(0, 0));
    write_story(&path, &story).unwrap();

    // Nothing has happened on the first stage yet: it asks the player.
    assert_eq!(
        phase_after(&host, &player, false).await,
        Some(on_the_way(0, 0))
    );
    // The clerk is in the picture still up, and is given no move: the party travels alone.
    let own = move_after(&host, &player, &["clerk: Safe roads."], "clerk").await;
    assert_eq!((own.speaker.as_str(), own.kind), (player.as_str(), None));
    let again = move_after(&host, &player, &["clerk: Safe roads."], &player).await;
    assert_eq!(again.speaker, player);
    assert_eq!(host.calls(), 0, "no model is asked on the way");

    // A move made there does not pass the first stage: the party is asked again.
    assert_eq!(
        phase_after(&host, &player, false).await,
        Some(on_the_way(0, 2))
    );
    // The first stage gives way when a player goes on, the next at once, with no stage judge.
    assert_eq!(
        phase_after(&host, &player, true).await,
        Some(on_the_way(1, 0))
    );
    assert_eq!(
        phase_after(&host, &player, false).await,
        Some(PlayPhase::Place {
            place: "vault".to_owned()
        })
    );
    assert_eq!(host.calls(), 0);
    let lines = host.persona_lines();
    for line in [
        "PERSONA story_stage_passed stage=lane number=1 moves=2 set_off=false passed=false",
        "PERSONA story_stage_passed stage=lane number=1 moves=2 set_off=true passed=true",
        "PERSONA story_stage_passed stage=stair number=2 moves=0 set_off=false passed=true",
    ] {
        assert!(lines.contains(&line.to_owned()), "{line}: {lines:?}");
    }
}

/// Live run 5: a party of one was alone on the lane, every ask for a move there was refused
/// ("fewer than two people"), and the way-on card never passed the stage.
#[tokio::test]
async fn a_party_of_one_sets_off_looks_goes_on_and_arrives_with_nobody_asked() {
    let player = crate::seat::scenario::persona_of(3);
    let host = library_host(&player, Vec::new()).await;
    let path = story_path(&host.running.state);
    let mut story = super::story::read_story(&path).unwrap();
    story.ways = serde_json::from_value(json!([{
        "from": "library", "to": "vault",
        "stages": [
            {"id": "lane", "sight": "a narrow lane", "worth_a_look": "an old iron hook"},
            {"id": "stair", "sight": "a worn stair"}
        ]
    }]))
    .unwrap();
    story.served = vec!["library".to_owned()];
    story.phase = Some(PlayPhase::Place {
        place: "library".to_owned(),
    });
    write_story(&path, &story).unwrap();
    let on_the_way = |stage: usize, moves: usize| PlayPhase::Way {
        from: "library".to_owned(),
        to: "vault".to_owned(),
        stage,
        moves,
    };
    let alone = [player.as_str()];
    let own_move = |reply: NextReply| {
        let DevReply::Done { value } = reply else {
            panic!("next: {reply:?}");
        };
        assert_eq!(
            (value.speaker.as_str(), value.kind),
            (player.as_str(), None)
        );
        assert_eq!(
            (value.served, &value.move_to, value.end),
            (false, &None, false)
        );
    };

    // At the place one person is no scene: the ask is refused there, as before.
    let said = ["clerk: Safe roads."];
    let refused = move_among(&host, &alone, &said, "clerk").await;
    assert!(matches!(refused, DevReply::Rejected { .. }), "{refused:?}");

    // The player sets off from the served place: the party of one is on the lane.
    assert_eq!(
        phase_among(&host, &alone, true).await,
        Some(on_the_way(0, 0))
    );
    // The move there is the player's own: the seat is asked, the storyteller is not.
    own_move(move_among(&host, &alone, &said, "clerk").await);
    // The player looks at the hook: the stage stays, and the move is theirs again.
    assert_eq!(
        phase_among(&host, &alone, false).await,
        Some(on_the_way(0, 1))
    );
    own_move(move_among(&host, &alone, &said, &player).await);
    // The way-on card: the party goes on, the later stage passes at once, and it arrives.
    assert_eq!(
        phase_among(&host, &alone, true).await,
        Some(on_the_way(1, 0))
    );
    assert_eq!(
        phase_among(&host, &alone, false).await,
        Some(PlayPhase::Place {
            place: "vault".to_owned()
        })
    );
    assert_eq!(
        host.calls(),
        0,
        "no model is asked from the set-off to the arrival"
    );
    let lines = host.persona_lines();
    for line in [
        "PERSONA story_set_off place=library to=vault left=true",
        "PERSONA story_stage_passed stage=lane number=1 moves=1 set_off=false passed=false",
        "PERSONA story_stage_passed stage=lane number=1 moves=2 set_off=true passed=true",
        "PERSONA story_stage_passed stage=stair number=2 moves=0 set_off=false passed=true",
    ] {
        assert!(lines.contains(&line.to_owned()), "{line}: {lines:?}");
    }
}

/// A player who says they set off before the place has given what it offers stays.
#[tokio::test]
async fn at_a_seated_table_a_place_not_served_is_not_left_by_setting_off() {
    let player = crate::seat::scenario::persona_of(3);
    let not_served = json!({"why": "nothing asked yet", "served": false, "struck": false});
    let host = library_host(&player, vec![not_served]).await;
    next_move(&host, &player, &["clerk: Mind the wet floor."]).await;

    let phase = phase_after(&host, &player, true).await;

    assert_eq!(
        phase,
        Some(PlayPhase::Place {
            place: "library".to_owned()
        })
    );
    let refused = "PERSONA story_set_off place=library to=- left=false".to_owned();
    assert!(host.persona_lines().contains(&refused));
}

#[tokio::test]
async fn in_a_story_with_no_seats_the_game_master_sets_a_players_goal() {
    let not_served = json!({"why": "nothing asked yet", "served": false, "struck": false});
    let ask = json!({"speaker": "person-1", "to": "person-2", "kind": "talk",
                     "goal": "Ask the reader at the desk what is kept here.", "end": false});
    let [no_name, known] = goal_stands();
    let host = library_host("warrior", vec![not_served, ask, no_name, known]).await;

    let next = next_move(&host, "warrior", &["clerk: Mind the wet floor."]).await;

    assert_eq!(host.calls(), 4);
    assert_eq!(
        (next.speaker.as_str(), next.kind),
        ("warrior", Some(MoveKind::Talk))
    );
    assert_eq!(next.goal, "Ask the reader at the desk what is kept here.");
}
