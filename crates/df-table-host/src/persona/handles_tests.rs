//! What a character calls the others: a stranger's id (which may carry a name) is never shown,
//! only a handle; a known name's id is; the answer's handles read back to ids.

use df_content::persona::{Appraisal, Attention, Attitude, Noticed, PersonaState, Relationship};

use super::handles::Handles;

fn state(known: &[&str]) -> PersonaState {
    PersonaState {
        id: "weapon_seller".to_owned(),
        turn: 0,
        emotions: Vec::new(),
        mood: Default::default(),
        attention: Attention::default(),
        relationships: Vec::new(),
        known_names: known.iter().map(|id| (*id).to_owned()).collect(),
    }
}

#[test]
fn a_stranger_is_a_handle_and_a_known_name_its_id() {
    let handles = Handles::new(
        &state(&["warrior"]),
        &[],
        ["mara_adventurer", "warrior", "jory_adventurer"],
    );
    assert_eq!(handles.shown("mara_adventurer"), "person-1");
    assert_eq!(handles.shown("warrior"), "warrior");
    assert_eq!(handles.shown("jory_adventurer"), "person-2");
    assert_eq!(
        handles.shown("bram_adventurer"),
        "someone",
        "an id not told of has no name"
    );
    assert_eq!(
        handles.id_of("person-2").as_deref(),
        Some("jory_adventurer")
    );
    assert_eq!(handles.id_of("person-9"), None);
}

#[test]
fn a_party_member_knows_the_others_of_the_party_by_name_and_no_one_else_does() {
    let party = ["weapon_seller".to_owned(), "mara_adventurer".to_owned()];
    let fellow = Handles::new(&state(&[]), &party, ["mara_adventurer", "jory_adventurer"]);
    assert_eq!(fellow.shown("mara_adventurer"), "mara_adventurer");
    assert_eq!(fellow.shown("jory_adventurer"), "person-1");
    let mut outsider = state(&[]);
    outsider.id = "innkeeper".to_owned();
    let stranger = Handles::new(&outsider, &party, ["mara_adventurer"]);
    assert_eq!(stranger.shown("mara_adventurer"), "person-1");
}

#[test]
fn recent_labels_briefs_and_the_state_carry_no_strangers_id() {
    let mut met = state(&[]);
    met.relationships = vec![Relationship {
        toward: "mara_adventurer".to_owned(),
        attitude: Attitude::Indifferent,
        rapport: 4,
    }];
    met.attention = Attention {
        focus: Some("mara_adventurer".to_owned()),
        topic: None,
        noticed: vec![Noticed {
            speaker: "mara_adventurer".to_owned(),
            gist: "asked about the fuller".to_owned(),
        }],
    };
    let handles = Handles::new(&met, &[], ["mara_adventurer"]);
    assert_eq!(
        handles.recent_line("mara_adventurer: How was the fuller cut?"),
        "person-1: How was the fuller cut?"
    );
    assert_eq!(handles.recent_line("no label here"), "no label here");
    let shown = serde_json::to_string(&handles.state(&met)).unwrap();
    assert!(!shown.contains("mara"), "{shown}");
}

#[test]
fn an_answers_handles_read_back_to_ids() {
    let handles = Handles::new(&state(&[]), &[], ["mara_adventurer"]);
    let appraisal = Appraisal {
        emotions: Vec::new(),
        toward: Some("person-1".to_owned()),
        rapport_delta: Some(3),
        attention: Attention {
            focus: Some("person-1".to_owned()),
            topic: None,
            noticed: vec![Noticed {
                speaker: "person-1".to_owned(),
                gist: "doubted the runes".to_owned(),
            }],
        },
        tone: None,
    };
    let read = handles.appraisal_ids(appraisal);
    assert_eq!(read.toward.as_deref(), Some("mara_adventurer"));
    assert_eq!(read.attention.focus.as_deref(), Some("mara_adventurer"));
    assert_eq!(read.attention.noticed[0].speaker, "mara_adventurer");
}

#[test]
fn the_character_itself_known_names_and_unknown_labels_are_shown_as_the_rule_says() {
    let handles = Handles::new(&state(&["warrior"]), &[], ["mara_adventurer"]);
    assert_eq!(handles.shown("weapon_seller"), "weapon_seller", "itself");
    assert_eq!(
        handles.shown("warrior"),
        "warrior",
        "a known name, even unlisted"
    );
    assert_eq!(
        handles.recent_line("weapon_seller: Fair trade."),
        "weapon_seller: Fair trade."
    );
    assert_eq!(
        handles.recent_line("Mara: Hello."),
        "someone: Hello.",
        "a display name"
    );
    assert_eq!(
        handles.recent_line("bram_adventurer: Hm."),
        "someone: Hm.",
        "an id gone"
    );
}

#[test]
fn a_stall_keeper_in_the_world_facts_is_shown_as_the_character_knows_them() {
    let facts = serde_json::json!({"stalls": [{"keeper": "weapon_seller", "items": []}]});
    let mut stranger = state(&[]);
    stranger.id = "mara_adventurer".to_owned();
    let seen = Handles::new(&stranger, &[], ["weapon_seller"]).world_facts(facts.clone());
    assert_eq!(seen["stalls"][0]["keeper"], "person-1");
    let own = Handles::new(&state(&[]), &[], ["mara_adventurer"]).world_facts(facts);
    assert_eq!(
        own["stalls"][0]["keeper"], "weapon_seller",
        "the keeper's own stall"
    );
}

#[test]
fn a_text_carrying_a_storyteller_handle_is_seen() {
    let handles = Handles::author(["warrior", "harbour_merchant"]);
    assert!(handles.carried_by("Ask person-2 where he was."));
    assert!(!handles.carried_by("Ask the merchant where he was."));
}

#[test]
fn handles_in_a_text_are_put_as_their_people_look() {
    let ids: Vec<String> = (1..=11).map(|n| format!("c{n}")).collect();
    let handles = Handles::author(ids.iter().map(String::as_str));
    let ten = handles.shown("c10");
    let one = handles.shown("c1");
    let text = format!("Ask {one} and {ten}.");
    let said = handles.with_looks(&text, |id| match id {
        "c1" => Some("the tall guard".to_owned()),
        "c10" => Some("the old woman".to_owned()),
        _ => None,
    });
    assert_eq!(said, "Ask the tall guard and the old woman.");
    assert!(!handles.carried_by(&said));
}

#[test]
fn a_handle_is_put_as_a_look_only_as_a_whole_token() {
    let ids: Vec<String> = (1..=12).map(|n| format!("c{n}")).collect();
    let handles = Handles::author(ids.iter().map(String::as_str));
    let one = handles.shown("c1");
    let twelve = handles.shown("c12");
    let text = format!("Ask {one}, not {twelve} or x{one} or {one}_b.");
    let said = handles.with_looks(&text, |id| (id == "c1").then(|| "<look>".to_owned()));
    assert_eq!(
        said,
        format!("Ask <look>, not {twelve} or x{one} or {one}_b.")
    );
}

/// Live run 4: the accused was `person-1` and the seat's hero `person-11`, and goals were
/// written to the one as if to the other.
#[test]
fn among_ten_or_more_no_storyteller_handle_is_the_start_of_another() {
    let few = Handles::author(["warrior", "harbour_merchant"]);
    assert_eq!(few.shown("harbour_merchant"), "person-2");
    let ids: Vec<String> = (1..=11).map(|n| format!("c{n}")).collect();
    let handles = Handles::author(ids.iter().map(String::as_str));
    assert_eq!(handles.shown("c1"), "person-01");
    assert_eq!(handles.shown("c11"), "person-11");
    let shown: Vec<String> = ids.iter().map(|id| handles.shown(id)).collect();
    for (at, handle) in shown.iter().enumerate() {
        let others = shown.iter().enumerate().filter(|(other, _)| *other != at);
        for (_, other) in others {
            assert!(
                !other.starts_with(handle.as_str()),
                "{handle} starts {other}"
            );
        }
    }
    assert_eq!(handles.id_of("person-01").as_deref(), Some("c1"));
}

#[test]
fn a_handle_is_carried_only_as_a_whole_token() {
    let handles = Handles::author(["warrior", "harbour_merchant"]);
    assert!(
        !handles.carried_by("Ask person-12 and xperson-1 and person-1_b."),
        "person-1 is no part of person-12, xperson-1 or person-1_b"
    );
    assert!(handles.carried_by("Ask person-1."));
}
