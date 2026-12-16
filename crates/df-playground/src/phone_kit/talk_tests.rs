//! The Talk panel's decisions: whom the hero addresses and the thread as turns.

use crate::lobby::model::BubbleTone;
use crate::phone_kit::talk::{CastMember, TalkPanel, ThreadLine};

fn line(speaker: &str, voice: BubbleTone, text: &str) -> ThreadLine {
    ThreadLine {
        speaker: speaker.to_owned(),
        voice,
        text: text.to_owned(),
        portrait: None,
        crop: None,
    }
}

#[test]
fn the_address_line_names_the_person_or_the_room() {
    let mut panel = TalkPanel::default();
    assert_eq!(panel.addressing_text(), "Speaking to the room");
    panel.addressing = Some("Mara Voss".to_owned());
    assert_eq!(panel.addressing_text(), "Speaking to Mara Voss");
    assert!(panel.is_addressed("Mara Voss"));
    assert!(!panel.is_addressed("Dain Rusk"));
}

#[test]
fn neighbouring_lines_of_one_speaker_are_one_turn_with_the_name_once() {
    let panel = TalkPanel {
        thread: vec![
            line("Rylan", BubbleTone::Hero, "A room, please."),
            line("Mara Voss", BubbleTone::Npc, "Rooms I have."),
            line("Mara Voss", BubbleTone::Npc, "Quiet words cost extra."),
            line("Rylan", BubbleTone::Hero, "How much?"),
        ],
        ..TalkPanel::default()
    };
    let turns = panel.turns();
    assert_eq!(turns.len(), 3);
    assert_eq!(turns[1].speaker, "Mara Voss");
    assert_eq!(
        turns[1].lines,
        vec!["Rooms I have.", "Quiet words cost extra."]
    );
    assert_eq!(turns[2].voice, BubbleTone::Hero);
}

#[test]
fn cast_selection_tracks_room_and_explicitly_selected_members() {
    let mara = CastMember {
        name: "Mara Voss".to_owned(),
        portrait: None,
        known_as: None,
        selected: true,
        action: Some("pages:to-mara".to_owned()),
        crop: None,
    };
    let dain = CastMember {
        name: "Dain Rusk".to_owned(),
        portrait: None,
        known_as: None,
        selected: false,
        action: Some("pages:to-dain".to_owned()),
        crop: None,
    };
    let panel = TalkPanel {
        cast: vec![mara.clone(), dain.clone()],
        addressing: Some("Mara Voss".to_owned()),
        room_action: Some("pages:to-room".to_owned()),
        ..TalkPanel::default()
    };
    assert!(!panel.is_room_addressed());
    assert!(panel.is_member_addressed(&mara));
    assert!(!panel.is_member_addressed(&dain));

    let room = TalkPanel {
        cast: vec![dain],
        addressing: None,
        room_action: Some("pages:to-room".to_owned()),
        ..TalkPanel::default()
    };
    assert!(room.is_room_addressed());
    assert_eq!(room.addressing_text(), "Speaking to the room");
}

#[test]
fn speaker_turns_carry_line_portrait_or_fall_back_to_cast_portrait() {
    let mara = CastMember {
        name: "Mara Voss".to_owned(),
        portrait: Some("mara.webp".to_owned()),
        known_as: None,
        selected: false,
        action: None,
        crop: None,
    };
    let mut hero_line = line("Rylan", BubbleTone::Hero, "Any news from Pier Nine?");
    hero_line.portrait = Some("rylan.webp".to_owned());
    let panel = TalkPanel {
        cast: vec![mara],
        addressing: None,
        room_action: None,
        thread: vec![hero_line, line("Mara Voss", BubbleTone::Npc, "Two barges.")],
        ..TalkPanel::default()
    };
    let turns = panel.turns();
    assert_eq!(turns[0].portrait, Some("rylan.webp"));
    assert_eq!(turns[1].portrait, Some("mara.webp"));
}
