//! The dungeon master: its answer read, what it is told kept apart from what is hidden, and its box
//! up as long as its newest line needs.

use serde_json::{Value, json};

use df_content::persona::backfill::NarrativeGuidance;

use super::routes::rest_of_narration;
use super::story::{
    Story, StoryBeat, StoryCharacter, StoryEvidence, StoryItem, StoryNarration, StoryScene,
};
use super::story_clues::{Finding, Findings};
use super::story_narrate::{
    Moment, NarrateRequest, Told, closing_facts, known_and_hidden, proof_complete, read_narration,
};
use super::story_way::{PlayPhase, StoryWay, WayStage};

#[test]
fn the_narrator_speaks_a_line_keeps_silent_or_is_refused_a_word_with_no_line() {
    assert_eq!(
        read_narration(&json!({"speak": false, "line": null})).unwrap(),
        None
    );
    assert_eq!(
        read_narration(&json!({"speak": false, "line": "Unasked."})).unwrap(),
        None,
        "a line it chose not to speak is not spoken"
    );
    assert_eq!(
        read_narration(&json!({"speak": true, "line": "  You stand in the hall.  "})).unwrap(),
        Some("You stand in the hall.".to_owned())
    );
    for empty in [json!(null), json!("   ")] {
        assert!(
            read_narration(&json!({"speak": true, "line": empty})).is_err(),
            "{empty}"
        );
    }
    assert!(read_narration(&json!({"line": "No flag."})).is_err());
}

#[test]
fn every_moment_reads_back_from_its_key_and_its_serde_name() {
    for moment in Moment::ALL {
        assert_eq!(Moment::from_key(moment.key()), Some(moment));
        assert_eq!(serde_json::to_value(moment).unwrap(), json!(moment.key()));
    }
    assert_eq!(Moment::from_key("ending"), None);
}

fn piece(id: &str) -> StoryEvidence {
    StoryEvidence {
        id: id.to_owned(),
        what: format!("the {id}"),
        planted_by: "rival".to_owned(),
        flaw: format!("what the {id} gives away"),
        up_close: format!("how the {id} looks"),
        needs: Vec::new(),
    }
}

/// A vault with a record and a seal on show, a ledger elsewhere, and a keeper with a secret.
fn story() -> Story {
    let scene = |id: &str| StoryScene {
        id: id.to_owned(),
        place: format!("the {id}"),
        dressing: vec![format!("a lamp in the {id}")],
        danger: format!("what lurks in the {id}"),
        music: String::new(),
    };
    let beat = |id: &str, exhibits: &[&str]| StoryBeat {
        id: format!("beat_{id}"),
        scene: id.to_owned(),
        happens: String::new(),
        turns_on: String::new(),
        leads: String::new(),
        moves: Vec::new(),
        exhibits: exhibits.iter().map(|id| (*id).to_owned()).collect(),
    };
    Story {
        genre: Default::default(),
        title: "The Seal".to_owned(),
        hook: "the hook in the open".to_owned(),
        truth: "the truth of it".to_owned(),
        culprit: "rival".to_owned(),
        motive: "the motive of it".to_owned(),
        closing_questions: Vec::new(),
        scenes: vec![scene("vault"), scene("library")],
        characters: vec![StoryCharacter {
            id: "keeper".to_owned(),
            name: "Oda Venn".to_owned(),
            new: false,
            part: String::new(),
            role: String::new(),
            look: String::new(),
            guidance: NarrativeGuidance::default(),
            backstory: Default::default(),
            secrets: vec![
                serde_json::from_value(json!({"id": "debt", "text": "the keeper's secret"}))
                    .unwrap(),
            ],
        }],
        bonds: Vec::new(),
        evidence: vec![piece("record"), piece("seal"), piece("ledger")],
        beats: vec![
            beat("vault", &["record", "seal"]),
            beat("library", &["ledger"]),
        ],
        encounters: Vec::new(),
        surprises: Vec::new(),
        ways: Vec::new(),
        items: vec![StoryItem {
            id: "seal_sheet".to_owned(),
            name: "a cracked wax disc".to_owned(),
            place: "vault".to_owned(),
            look: String::new(),
            evidence: Some("seal".to_owned()),
            picture: None,
        }],
        narration: vec![
            StoryNarration {
                place: "vault".to_owned(),
                line: "The water rises around you.".to_owned(),
            },
            StoryNarration {
                place: "library".to_owned(),
                line: "Dust hangs over the shelves.".to_owned(),
            },
        ],
        struck: Vec::new(),
        served: Vec::new(),
        revealable: None,
        findings: Findings::default(),
        phase: None,
        company: Default::default(),
        steering: Default::default(),
        world_experience: Default::default(),
    }
}

fn request() -> NarrateRequest {
    NarrateRequest {
        place: "vault".to_owned(),
        moment: Moment::Found,
        recent: vec!["warrior: Look at this.".to_owned()],
        clues: Vec::new(),
        told: super::story_narrate::Told::default(),
        model: None,
    }
}

/// `story` with `seen` and `worked_out` found at the vault, as the clue route keeps them.
fn found(mut story: Story, seen: &[&str], worked_out: &[&str]) -> Story {
    let at = |ids: &[&str]| {
        ids.iter()
            .map(|id| Finding {
                piece: (*id).to_owned(),
                place: "vault".to_owned(),
                line: "warrior: Look at this.".to_owned(),
            })
            .collect()
    };
    story.findings = Findings {
        seen: at(seen),
        worked_out: at(worked_out),
    };
    story
}

fn has(value: &Value, text: &str) -> bool {
    value.to_string().contains(text)
}

/// Live run 6: the purse was seen, then worked out, and both times the narrator told the clapper
/// found two moves before, and what had not been worked out yet.
#[test]
fn a_finding_is_told_the_pieces_this_move_found_and_no_other() {
    let story = found(story(), &["record", "seal"], &["seal"]);
    let known = |request: &NarrateRequest| known_and_hidden(&story, request).0["known"].clone();
    // Nothing named: as before, the narrator has only everything found so far.
    assert_eq!(known(&request())["just_now"], Value::Null);
    let seen_now = NarrateRequest {
        clues: vec!["record".to_owned()],
        ..request()
    };
    assert_eq!(
        known(&seen_now)["just_now"],
        json!([{"name": "the record", "what_a_look_showed": "how the record looks",
                "what_it_means": null}])
    );
    let worked_now = NarrateRequest {
        moment: Moment::WorkedOut,
        clues: vec!["seal".to_owned()],
        ..request()
    };
    assert_eq!(
        known(&worked_now)["just_now"],
        json!([{"name": "a cracked wax disc", "what_a_look_showed": "how the seal looks",
                "what_it_means": "what the seal gives away"}])
    );
    assert_eq!(known(&worked_now)["found"].as_array().unwrap().len(), 2);
}

/// Live run 4: the arrival line at the first place said the hook again, nearly word for word,
/// right after Start had read it aloud, and every later arrival restated it.
#[test]
fn an_arrival_is_told_the_hook_was_told_but_for_an_unseated_storys_first_place() {
    let arrival = |place: &str| NarrateRequest {
        place: place.to_owned(),
        moment: Moment::Arrival,
        ..request()
    };
    let just_read = |story: &Story, request: &NarrateRequest| {
        known_and_hidden(story, request).0["known"]["hook_told"].clone()
    };
    let mut seated = story();
    let mut hero = seated.characters[0].clone();
    hero.id = crate::seat::scenario::persona_of(3);
    hero.part = super::story_next::PLAYER.to_owned();
    hero.secrets.clear();
    seated.characters.push(hero);
    assert!(seated.seated());

    // Start read the hook to people seated: no arrival says it again, at any place.
    assert_eq!(just_read(&seated, &arrival("vault")), true);
    assert_eq!(just_read(&seated, &arrival("library")), true);
    // A story nobody is seated at tells its hook at the first place, and only there.
    assert_eq!(just_read(&story(), &arrival("vault")), false);
    assert_eq!(just_read(&story(), &arrival("library")), true);
    // The flag is the arrival's: no other moment sets the scene.
    assert_eq!(just_read(&seated, &request()), false);
}

/// Live run 4: the party rang the bell against the river and was told a recap of its clues; the
/// story then ended with no word of what became of anything.
#[test]
fn a_stand_and_an_epilogue_are_told_the_danger_and_the_truth_for_the_narrator_alone() {
    let mut story = story();
    story.beats[0].turns_on = "whether the seal is broken in time".to_owned();
    story.characters[0].role = "keeper of the vault".to_owned();
    story.characters[0].part = "witness".to_owned();
    let vault = story.scenes[0].clone();
    let stand = NarrateRequest {
        moment: Moment::Stand,
        told: Told {
            deed: Some("I break the seal.".to_owned()),
            outcome: Some("The roll came out: success.".to_owned()),
            ..Told::default()
        },
        ..request()
    };
    let told = closing_facts(&story, &vault, &stand, &[]);
    assert_eq!(told["danger"], "what lurks in the vault");
    assert_eq!(
        told["stand"],
        json!({
            "deed": "I break the seal.", "outcome": "The roll came out: success.",
            "impossible": false
        })
    );
    assert_eq!(
        told["storyteller_only"],
        json!({"truth": "the truth of it", "turns_on": ["whether the seal is broken in time"]})
    );

    let epilogue = NarrateRequest {
        moment: Moment::Epilogue,
        ..request()
    };
    let keeper_here = [story.characters[0].id.clone()];
    let told = closing_facts(&story, &vault, &epilogue, &keeper_here);
    assert_eq!(told["danger_struck"], false);
    assert_eq!(
        told["people"],
        json!([{"who": "keeper of the vault", "part": "witness", "here": true}]),
        "the people of the story by their office, never by name, and whether they are there"
    );
    // Follow-up 12: the closing answers the hook's question from what play established.
    assert_eq!(told["closing"]["question"], story.hook);
    let pieces = story.evidence.len();
    assert_eq!(
        told["closing"]["proof"],
        json!({"pieces": pieces, "found": 0, "worked_out": 0, "complete": false})
    );
    let ids: Vec<String> = story
        .evidence
        .iter()
        .map(|piece| piece.id.clone())
        .collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let proven = found(story.clone(), &ids, &ids);
    assert!(proof_complete(&proven) && !proof_complete(&story));
    assert_eq!(
        closing_facts(&proven, &vault, &epilogue, &[])["closing"]["proof"],
        json!({"pieces": pieces, "found": pieces, "worked_out": pieces, "complete": true})
    );
    assert!(!has(&told["people"], "Oda Venn"), "{told}");
    assert_eq!(told["storyteller_only"]["truth"], "the truth of it");
    assert_eq!(
        told["storyteller_only"]["behind_it"]["why"],
        "the motive of it"
    );
    assert!(Moment::Stand.closes() && Moment::Epilogue.closes());
    // Follow-up 20: a middle place's danger coming upon the party is told from the danger alone.
    let danger = NarrateRequest {
        moment: Moment::Danger,
        ..request()
    };
    assert_eq!(
        closing_facts(&story, &vault, &danger, &[]),
        json!({"danger": "what lurks in the vault"})
    );
    assert!(Moment::Danger.always_told() && !Moment::Danger.closes());
    assert!(!Moment::Stand.of_the_world() && !Moment::Found.closes());

    // Once the danger has struck at the place the party has met it: it is known there, and
    // nowhere else.
    let known = |story: &Story, request: &NarrateRequest| {
        known_and_hidden(story, request).0["known"]["danger_struck"].clone()
    };
    assert_eq!(known(&story, &request()), Value::Null);
    story.struck.push("vault".to_owned());
    assert_eq!(known(&story, &request()), "what lurks in the vault");
    let elsewhere = NarrateRequest {
        place: "library".to_owned(),
        ..request()
    };
    assert_eq!(known(&story, &elsewhere), Value::Null);
    assert_eq!(
        closing_facts(&story, &vault, &epilogue, &[])["danger_struck"],
        true
    );
}

#[test]
fn the_narrator_is_told_what_was_found_and_never_what_is_hidden() {
    let story = story();
    let (shown, hidden) = known_and_hidden(&found(story.clone(), &["record"], &[]), &request());
    assert!(has(&shown, "how the record looks"), "{shown}");
    assert!(has(&shown, "the hook in the open"), "{shown}");
    assert!(has(&shown, "warrior: Look at this."), "{shown}");
    assert_eq!(
        shown["known"]["you_told"],
        json!(["The water rises around you."]),
        "the narrator is told its own lines here, not those of another place"
    );
    assert_eq!(
        shown["unseen_here"],
        json!(["a cracked wax disc"]),
        "the seal not yet looked at is named by its sheet, and the ledger is elsewhere"
    );
    for secret in [
        "the truth of it",
        "the motive of it",
        "the keeper's secret",
        "what lurks in the vault",
        "how the seal looks",
        "what the seal gives away",
        "what the record gives away",
    ] {
        assert!(
            !has(&shown, secret),
            "{secret} reached the narrator: {shown}"
        );
        assert!(
            has(&hidden, secret),
            "{secret} is not judged hidden: {hidden}"
        );
    }
    assert!(
        !has(&hidden, "ledger looks"),
        "a piece elsewhere is not one a look here would show"
    );
}

#[test]
fn what_a_found_thing_means_is_told_once_it_is_worked_out() {
    let story = story();
    let (shown, hidden) =
        known_and_hidden(&found(story.clone(), &["record"], &["record"]), &request());
    assert!(has(&shown, "what the record gives away"), "{shown}");
    assert!(
        !has(&hidden["not_yet_worked_out"], "what the record gives away"),
        "{hidden}"
    );
    let (everything, _) =
        known_and_hidden(&found(story.clone(), &["record", "seal"], &[]), &request());
    assert_eq!(everything["unseen_here"], json!([]));
}

#[test]
fn which_found_pieces_belong_together_is_judged_hidden_and_never_told_to_the_narrator() {
    let mut story = story();
    story.evidence[1].needs = vec!["record".to_owned()];
    let (shown, hidden) = known_and_hidden(
        &found(story.clone(), &["record", "seal"], &["record"]),
        &request(),
    );
    let keys: Vec<&String> = shown.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["known", "unseen_here"],
        "the narrator gets no pairing data: {shown}"
    );
    assert!(
        !has(&shown, "needs") && !has(&shown, "with"),
        "no link between pieces reaches the narrator: {shown}"
    );
    assert_eq!(
        hidden["links_not_worked_out"],
        json!([{"piece": "a cracked wax disc", "worked_out_with": ["the record"]}]),
        "the hidden judge holds the seal's link to the record as not yet worked out"
    );
    let (_, worked) = known_and_hidden(
        &found(story.clone(), &["record", "seal"], &["record", "seal"]),
        &request(),
    );
    assert_eq!(
        worked["links_not_worked_out"],
        json!([]),
        "a link the party worked out is no longer hidden"
    );
}

/// `story` with the party on the second stretch of the way from the vault to the library, and a
/// line the narrator said on the first.
fn on_the_way(mut story: Story) -> Story {
    let stage = |id: &str, worth_a_look: Option<&str>| WayStage {
        id: id.to_owned(),
        sight: format!("the sight of the {id}"),
        worth_a_look: worth_a_look.map(str::to_owned),
        plate: None,
    };
    story.ways = vec![StoryWay {
        from: "vault".to_owned(),
        to: "library".to_owned(),
        stages: vec![
            stage("stair", None),
            stage("arch", Some("fresh scratches on the arch")),
        ],
    }];
    story.phase = Some(PlayPhase::Way {
        from: "vault".to_owned(),
        to: "library".to_owned(),
        stage: 1,
        moves: 0,
    });
    story.narration.push(StoryNarration {
        place: "stair".to_owned(),
        line: "The stair winds down.".to_owned(),
    });
    story
}

#[test]
fn on_the_way_the_narrator_is_told_the_stretch_and_never_the_danger_ahead() {
    let story = on_the_way(story());
    let approach = NarrateRequest {
        moment: Moment::Approach,
        ..request()
    };
    let (shown, hidden) = known_and_hidden(&story, &approach);
    assert_eq!(
        shown["known"]["on_the_way"],
        json!({"sight": "the sight of the arch", "worth_a_look": "fresh scratches on the arch"})
    );
    assert_eq!(
        shown["known"]["you_told"],
        json!(["The stair winds down."]),
        "its lines on this way, not those of the place left"
    );
    assert_eq!(
        shown["unseen_here"],
        json!([]),
        "nothing of the place left is on show on the way"
    );
    assert!(!has(&shown, "what lurks in the library"), "{shown}");
    assert!(
        has(&hidden["danger"], "what lurks in the library"),
        "the danger ahead is hidden: {hidden}"
    );
    let (at_the_vault, _) = known_and_hidden(&story, &request());
    assert_eq!(
        at_the_vault["known"]["on_the_way"],
        Value::Null,
        "another moment is told nothing of the way"
    );
}

/// A host showing a plain fixture, on the clock `start_paused` stops.
async fn shown_host() -> crate::test_support::Running {
    use crate::test_support::{STARTER_FILES, start};
    let running = start(&STARTER_FILES).await;
    running.write_asset("media/plate.png", "plate.png");
    running.write_asset(
        "fixtures/one.json",
        concat!(
            r#"{"name": "One", "tv": {"place": "Here", "status": {"kind": "ok"}, "elements": [], "#,
            r#""backdrop": {"media": "plate.png", "caption": null}}, "#,
            r#""phone": {"hero": "Pip", "status": {"kind": "ok"}}}"#
        ),
    );
    running
}

/// Moves the paused clock on by `ms` and lets the clearing task, and the blocking work it waits
/// for, finish.
async fn pass(ms: u128) {
    tokio::time::advance(std::time::Duration::from_millis(u64::try_from(ms).unwrap())).await;
    for _ in 0..200 {
        tokio::task::yield_now().await;
        std::thread::yield_now();
    }
}

#[tokio::test(start_paused = true)]
async fn a_newer_line_keeps_the_box_up_past_the_first_lines_rest_and_then_it_clears() {
    let running = shown_host().await;
    let port = running.port;
    let run = |line: &'static str| async move {
        let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        crate::dev::run_dev(port, &words).await
    };
    let shown = || {
        running
            .state
            .playground()
            .snapshot()
            .scene
            .narration
            .set_value()
            .map(|narration| narration.text.clone())
    };
    let (first, second) = ("The rain has stopped.", "A bell rings below.");
    let said = run("persona narrate The rain has stopped.").await.unwrap();
    assert!(said.contains(first), "{said}");
    assert_eq!(shown().as_deref(), Some(first));
    let first_rest = rest_of_narration(first).as_millis();
    pass(first_rest - 2_000).await;
    run("persona narrate A bell rings below.").await.unwrap();
    // Past the first line's rest, before the second's.
    pass(3_000).await;
    assert_eq!(shown().as_deref(), Some(second));
    pass(rest_of_narration(second).as_millis()).await;
    assert_eq!(shown(), None, "the box leaves after the newest line's rest");
    assert!(
        run("persona narrate").await.is_err(),
        "a narration needs its words"
    );
}

#[test]
fn a_look_or_an_act_is_always_narrated_from_the_world_as_it_stands() {
    use super::intent::{IntentScene, SceneThing};
    use super::story_narrate::{Told, read_told, world_facts};
    // Silence is refused at a look or an act, and asked again.
    assert!(read_told(&json!({"line": null})).is_err());
    assert!(read_told(&json!({"line": "  "})).is_err());
    assert_eq!(
        read_told(&json!({"line": "The road runs back to the hills."})).unwrap(),
        Some("The road runs back to the hills.".to_owned())
    );
    assert!(Moment::Look.of_the_world() && Moment::Act.of_the_world());
    assert!(Moment::Answer.of_the_world());
    assert!(!Moment::Arrival.of_the_world());
    // No story: the narrator is told the place, what is in sight, who is there by what they do,
    // the picture and the deed.
    let look = NarrateRequest {
        moment: Moment::Look,
        told: Told {
            hero: Some("hero-11".to_owned()),
            deed: Some("I turn around and take in the view behind me".to_owned()),
            outcome: None,
            scene: Some("a dirt road toward a walled town's open gate".to_owned()),
            seen: vec!["a painted signboard hanging over the gate".to_owned()],
            ways: vec!["Into town".to_owned(), "Take the road".to_owned()],
            reads: true,
            hero_look: Some("a young man with shoulder-length blond curls".to_owned()),
            ..Told::default()
        },
        ..request()
    };
    let scene = IntentScene {
        place: Some("the road before the town gate".to_owned()),
        things: vec![SceneThing {
            id: "gate_sign".to_owned(),
            name: "sign over the gate".to_owned(),
            look: Some("a painted wooden board".to_owned()),
        }],
        people: Vec::new(),
        carries: Vec::new(),
    };
    let facts = world_facts(&look, &scene, &[json!({"who": "gate guard"})], &Value::Null);
    assert_eq!(facts["moment"], json!("look"));
    // A look that reads writing is told so: what is written is given as a fact of the place.
    assert_eq!(facts["world"]["reads"], json!(true));
    // The hero's look, so the figure walking ahead on the plate is told as "you".
    assert_eq!(
        facts["world"]["hero_look"],
        json!("a young man with shoulder-length blond curls")
    );
    // A look (and an answer) tells only what is: nothing happens in it; an act may change things.
    assert_eq!(facts["world"]["nothing_happens"], json!(true));
    let act = NarrateRequest {
        moment: Moment::Act,
        ..look.clone()
    };
    assert_eq!(
        world_facts(&act, &scene, &[], &Value::Null)["world"]["nothing_happens"],
        json!(false)
    );
    // An answer of what can be done here is told the ways on.
    let answer = NarrateRequest {
        moment: Moment::Answer,
        ..look.clone()
    };
    // An answer of how many coins they have left is told their purse, as the game keeps it.
    let purse = json!({"things": [{"name": "Torch", "count": 9}],
                       "coins": [{"name": "Gold piece", "count": 78}], "coins_worth_cp": 7800});
    let answered = world_facts(&answer, &scene, &[], &purse);
    assert_eq!(answered["world"]["carries"], purse);
    assert_eq!(answered["world"]["nothing_happens"], json!(true));
    assert_eq!(
        answered["world"]["ways"],
        json!(["Into town", "Take the road"])
    );
    assert_eq!(
        facts["world"]["place"],
        json!("the road before the town gate")
    );
    assert_eq!(
        facts["world"]["in_sight"],
        json!([{"name": "sign over the gate", "look": "a painted wooden board"}])
    );
    assert_eq!(facts["world"]["people"], json!([{"who": "gate guard"}]));
    assert_eq!(
        facts["world"]["deed"],
        json!("I turn around and take in the view behind me")
    );
    // What the hero's eyes find on the picture is told as true, beside the scene's list.
    assert_eq!(
        facts["world"]["seen"],
        json!(["a painted signboard hanging over the gate"])
    );
    assert!(facts.get("hidden").is_none());
}

#[test]
fn what_the_hero_carries_is_told_in_pounds() {
    // Host 45: "how much does my pack weigh" was answered with no measure though the bag has one.
    assert!((super::story_narrate::pounds(62_560) - 62.56).abs() < 1e-9);
    assert!((super::story_narrate::pounds(150_000) - 150.0).abs() < 1e-9);
}

/// Follow-up 8: the story ended with no ending on the TV. The ending card carries the story's
/// title and what the party found, by name and by count, never what a piece means.
#[test]
fn the_ending_card_names_what_was_found_and_counts_what_was_worked_out() {
    use super::story_mark::{ending_card, found_words};
    let story = story();
    assert_eq!(found_words(&story), "You found none of the story's proof.");
    let one = found(story.clone(), &["record"], &[]);
    assert_eq!(
        found_words(&one),
        "You found the record. You did not work out what they mean."
    );
    let some = found(story.clone(), &["record", "seal", "ledger"], &["seal"]);
    assert_eq!(
        found_words(&some),
        "You found the record, a cracked wax disc and the ledger. You worked out 1 of 3."
    );
    let all = found(story.clone(), &["record", "seal"], &["record", "seal"]);
    let words = found_words(&all);
    assert_eq!(
        words,
        "You found the record and a cracked wax disc. You worked out all of it."
    );
    assert!(
        !has(&json!(words), "gives away"),
        "no piece's meaning: {words}"
    );
    let card = ending_card(&all);
    assert_eq!(
        (card.kicker.as_deref(), card.title.as_deref(), card.text),
        (Some("The End"), Some("The Seal"), Some(words))
    );
}

#[test]
fn genre_aware_epilogue_uses_story_genre_and_closing_questions() {
    let mut story = story();
    story.genre = df_narrative::StoryGenre::Romance;
    story.closing_questions = vec![
        "where the two hearts stand at dawn".to_owned(),
        "whether the wingman's bet paid off".to_owned(),
    ];
    story.surprises.push(df_narrative::StorySurprise {
        id: "secret_heir".to_owned(),
        kind: df_narrative::SurpriseKind::SecretIdentity,
        setup_scene: "vault".to_owned(),
        foreshadowing: "A signet ring hidden on a leather cord.".to_owned(),
        reveal_scene: "library".to_owned(),
        trigger_condition: "The toast is won.".to_owned(),
        truth_shift: "The innkeeper's niece is the duchy's runaway heir.".to_owned(),
        affected_characters: vec!["keeper".to_owned()],
    });
    story.steering.mark_surprise_sprung("secret_heir");

    let mut req = request();
    req.place = "library".to_owned();
    req.moment = Moment::Epilogue;
    let scene = story.scenes.iter().find(|s| s.id == "library").unwrap();
    let facts = super::story_narrate::closing_facts(&story, scene, &req, &[]);
    assert_eq!(facts["closing"]["genre"], json!("romance"));
    assert_eq!(
        facts["closing"]["questions"],
        json!([
            "where the two hearts stand at dawn",
            "whether the wingman's bet paid off"
        ])
    );
    assert_eq!(
        facts["closing"]["surprises_sprung"],
        json!(["The innkeeper's niece is the duchy's runaway heir."])
    );
}

#[test]
fn foreshadowing_and_unrevealed_surprises_stay_in_known_and_hidden_respecting_steering() {
    let mut story = story();
    story.surprises.push(df_narrative::StorySurprise {
        id: "double_cross".to_owned(),
        kind: df_narrative::SurpriseKind::Betrayal,
        setup_scene: "vault".to_owned(),
        foreshadowing: "A damp bootprint leads back toward the keeper's desk.".to_owned(),
        reveal_scene: "library".to_owned(),
        trigger_condition: "The ledger is opened.".to_owned(),
        truth_shift: "The keeper hired the thief to burn her own debt.".to_owned(),
        affected_characters: vec!["keeper".to_owned()],
    });
    let mut req = request();
    req.place = "vault".to_owned();
    req.moment = Moment::Arrival;

    let (shown, hidden) = known_and_hidden(&story, &req);
    assert_eq!(
        shown["known"]["foreshadow_here"],
        json!(["A damp bootprint leads back toward the keeper's desk."])
    );
    assert_eq!(
        hidden["unrevealed_surprises"],
        json!(["The keeper hired the thief to burn her own debt."])
    );

    story.steering.mark_surprise_foreshadowed("double_cross");
    story.steering.mark_surprise_sprung("double_cross");
    let (shown_after, hidden_after) = known_and_hidden(&story, &req);
    assert_eq!(shown_after["known"]["foreshadow_here"], json!([]));
    assert_eq!(hidden_after["unrevealed_surprises"], json!([]));
}

#[test]
fn world_facts_includes_live_df_world_and_df_experience_cues() {
    let mut story = story();
    story.world_experience.logical_ticks = 60;
    story
        .world_experience
        .npc_locations
        .insert("keeper".to_owned(), "vault".to_owned());
    story
        .world_experience
        .schedule_event(super::world_experience::StoryWorldEvent {
            id: "keeper_heads_to_library".to_owned(),
            label: "The keeper slips out toward the library.".to_owned(),
            due_tick: 60,
            npc_id: Some("keeper".to_owned()),
            from_place: Some("vault".to_owned()),
            to_place: Some("library".to_owned()),
            fired: false,
        });
    story
        .world_experience
        .schedule_env_delta(super::world_experience::StoryEnvDelta {
            place: "vault".to_owned(),
            condition: "torchlight_guttering".to_owned(),
            due_tick: 60,
            applied: false,
        });
    story.world_experience.record_seat_turn("seat_a");
    story
        .world_experience
        .seat_preferences
        .insert("seat_b".to_owned(), Default::default());

    let req = request();
    let (shown, _hidden) = known_and_hidden(&story, &req);
    let wx = &shown["known"]["world_experience"];
    assert_eq!(wx["logical_tick"], json!(60));
    assert_eq!(wx["due_events"][0]["id"], json!("keeper_heads_to_library"));
    assert_eq!(wx["npc_movements"][0]["npc_id"], json!("keeper"));
    assert_eq!(wx["npc_movements"][0]["to_place"], json!("library"));
    assert_eq!(
        wx["environmental_changes"][0]["condition"],
        json!("torchlight_guttering")
    );
    assert_eq!(wx["spotlight"]["recommended_seat"], json!("seat_b"));
    assert_eq!(wx["pacing"]["suggestion"], json!("continue"));
}

#[test]
fn stand_requires_a_server_committed_outcome_or_impossible_verdict() {
    use super::story_narrate::{StandVerdict, validate_stand_verdict};

    let missing_deed = Told {
        outcome: Some("Success: rolled 18 vs DC 15.".to_owned()),
        ..Told::default()
    };
    assert!(validate_stand_verdict(&missing_deed).is_err());

    let no_verdict = Told {
        deed: Some("I slay the shadow beast in one blow.".to_owned()),
        outcome: None,
        impossible: false,
        ..Told::default()
    };
    assert!(validate_stand_verdict(&no_verdict).is_err());

    let blank_outcome = Told {
        deed: Some("I break the seal.".to_owned()),
        outcome: Some("   ".to_owned()),
        impossible: false,
        ..Told::default()
    };
    assert!(validate_stand_verdict(&blank_outcome).is_err());

    let committed = Told {
        deed: Some("I strike the lock with my crowbar.".to_owned()),
        outcome: Some("Athletics 19 against 15: success.".to_owned()),
        impossible: false,
        ..Told::default()
    };
    assert_eq!(
        validate_stand_verdict(&committed).unwrap(),
        StandVerdict::CommittedOutcome("Athletics 19 against 15: success.".to_owned())
    );

    let impossible = Told {
        deed: Some("I cast Wish to erase the danger.".to_owned()),
        outcome: None,
        impossible: true,
        ..Told::default()
    };
    assert_eq!(
        validate_stand_verdict(&impossible).unwrap(),
        StandVerdict::Impossible
    );
}

#[test]
fn authority_verdict_parser_enforces_closed_schema_and_consistency() {
    use super::story_narrate::{
        AuthorityVerdict, AuthorityViolationKind, authority_schema, read_authority_verdict,
    };

    let schema = authority_schema();
    assert_eq!(schema["additionalProperties"], json!(false));
    assert_eq!(
        schema["properties"]["kind"]["enum"]
            .as_array()
            .map(Vec::len),
        Some(AuthorityViolationKind::ALL.len())
    );

    assert_eq!(
        read_authority_verdict(&json!({"violated": false, "kind": "none"})).unwrap(),
        AuthorityVerdict {
            violated: false,
            kind: AuthorityViolationKind::None,
        }
    );
    for (raw, expected) in [
        ("uncommitted_kill", AuthorityViolationKind::UncommittedKill),
        (
            "uncommitted_spell",
            AuthorityViolationKind::UncommittedSpell,
        ),
        (
            "uncommitted_item_or_gold",
            AuthorityViolationKind::UncommittedItemOrGold,
        ),
        (
            "uncommitted_teleport",
            AuthorityViolationKind::UncommittedTeleport,
        ),
        (
            "ignored_failure_or_impossibility",
            AuthorityViolationKind::IgnoredFailureOrImpossibility,
        ),
    ] {
        assert_eq!(
            read_authority_verdict(&json!({"violated": true, "kind": raw})).unwrap(),
            AuthorityVerdict {
                violated: true,
                kind: expected,
            }
        );
    }

    // Contradictory or unknown verdicts are rejected.
    assert!(read_authority_verdict(&json!({"violated": true, "kind": "none"})).is_err());
    assert!(
        read_authority_verdict(&json!({"violated": false, "kind": "uncommitted_kill"})).is_err()
    );
    assert!(read_authority_verdict(&json!({"violated": true, "kind": "invented"})).is_err());
}

#[tokio::test]
async fn narrator_retries_when_authority_verifier_rejects_uncommitted_kill_or_loot() {
    use std::sync::Arc;

    use super::fixtures::scripted_host_cast;
    use super::story_narrate::{NarrateReply, PERSONA_STORY_NARRATE};
    use crate::dev_client::{post_json, reply_value};
    use crate::speech::fixtures::FakePort;

    // Attempt 1: narrator hallucinates an uncommitted kill + 1000 gold loot.
    // `names_in` returns empty; `authority_violated` flags `uncommitted_kill`.
    // Attempt 2: narrator respects the server outcome and passes both checks.
    let host = scripted_host_cast(
        &[],
        vec![
            json!({"line": "You slay the merchant instantly and pocket a thousand gold pieces."}),
            json!({"naming": []}),
            json!({"violated": true, "kind": "uncommitted_kill"}),
            json!({"line": "The rules bar that strike; the merchant steps back untouched."}),
            json!({"naming": []}),
            json!({"violated": false, "kind": "none"}),
        ],
        Arc::new(FakePort::unconfigured()),
    )
    .await;

    let req = NarrateRequest {
        place: "roadside_inn".to_owned(),
        moment: Moment::Act,
        recent: Vec::new(),
        clues: Vec::new(),
        told: Told {
            hero: Some("hero-1".to_owned()),
            deed: Some("I stab the merchant and steal his gold.".to_owned()),
            outcome: None,
            impossible: true,
            stays: true,
            ..Told::default()
        },
        model: None,
    };

    let reply: NarrateReply = post_json(host.port, PERSONA_STORY_NARRATE, &req)
        .await
        .expect("route responds");
    let narration = reply_value(reply).expect("retried narration stands");
    assert_eq!(
        narration.line.as_deref(),
        Some("The rules bar that strike; the merchant steps back untouched.")
    );
    assert!(
        host.lines_starting_with("PERSONA story_narrate_retried")
            .iter()
            .any(|line| line.contains("why=authority")),
        "authority violation retry must be audited: {:?}",
        host.persona_lines()
    );
    let second_attempt_facts = host.facts_of(3);
    assert!(
        second_attempt_facts["previous_refusal"]
            .as_str()
            .unwrap_or_default()
            .contains("uncommitted kill"),
        "{second_attempt_facts}"
    );
}
