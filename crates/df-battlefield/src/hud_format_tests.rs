use crate::hud_format::{banner_text, concise_feed, ladder_row_note, plate_notes};
use crate::turn_order::RowMark;
use crate::turn_order_tests::{battle, combatant};
use crate::wire::{FeedLine, Side};

#[test]
fn banner_text_surfaces_phone_turns_reaction_prompts_and_draw_cleanly() {
    let mut combatants = vec![
        combatant("hero_aric", Side::Heroes, "fighter"),
        combatant("goblin_1", Side::Enemies, "goblin"),
    ];
    combatants[0].name = "Aric".to_owned();
    combatants[1].name = "Goblin 1".to_owned();

    let mut view = battle(combatants, Some("hero_aric"));
    view.waiting_on = Some("hero_aric".to_owned());
    let active = view.combatants.first();
    let phone_turn = banner_text(&view, active);
    assert_eq!(phone_turn.main, "Aric's turn");
    assert_eq!(phone_turn.note, "Choose on your phone");
    assert_eq!(phone_turn.round, "Round 2");

    view.active = Some("goblin_1".to_owned());
    view.waiting_on = Some("hero_aric".to_owned());
    let reaction = banner_text(&view, view.combatants.get(1));
    assert_eq!(reaction.main, "Goblin 1's turn");
    assert_eq!(reaction.note, "Waiting on Aric's reaction");

    view.winner = Some("draw".to_owned());
    view.phase = "ended".to_owned();
    let draw = banner_text(&view, None);
    assert_eq!(draw.main, "Battle ends in a draw");
}

#[test]
fn ladder_row_note_shows_active_phone_and_off_turn_reaction_clearly() {
    assert_eq!(
        ladder_row_note(RowMark::Active, false, false, true),
        "On phone"
    );
    assert_eq!(
        ladder_row_note(RowMark::Active, false, false, false),
        "Acting now"
    );
    assert_eq!(
        ladder_row_note(RowMark::Later, false, false, true),
        "Reaction \u{00b7} check phone"
    );
    assert_eq!(
        ladder_row_note(RowMark::Next, false, false, false),
        "Up next"
    );
    assert_eq!(ladder_row_note(RowMark::Later, true, false, false), "Down");
    assert_eq!(ladder_row_note(RowMark::Later, true, true, false), "Dead");
}

#[test]
fn plate_notes_deduplicate_and_capitalise_conditions() {
    let notes = plate_notes(
        &[
            "poisoned".to_owned(),
            "poisoned".to_owned(),
            "hunters_mark".to_owned(),
            "dead".to_owned(),
        ],
        None,
    );
    assert_eq!(notes.as_deref(), Some("Poisoned, Hunters mark"));
    assert_eq!(plate_notes(&[], None), None);
}

#[test]
fn concise_feed_drops_consecutive_duplicates_and_empty_turn_starts() {
    let line = |seq: u64, kind: &str, text: &str| FeedLine {
        seq,
        kind: kind.to_owned(),
        text: text.to_owned(),
        actor: None,
        target: None,
        shots: Vec::new(),
        cue: None,
        area: None,
        path: Vec::new(),
        motions: Vec::new(),
    };
    let feed = vec![
        line(1, "turn_start", "Aric's turn"),
        line(2, "turn_start", "Goblin 1's turn"),
        line(3, "move", "Goblin 1 moves 15 ft"),
        line(4, "move", "Goblin 1 moves 15 ft"),
        line(5, "attack_roll", "Goblin 1 attacks Aric: miss"),
    ];
    let kept = concise_feed(&feed);
    let seqs: Vec<u64> = kept.iter().map(|entry| entry.seq).collect();
    assert_eq!(seqs, [2, 3, 5]);
}
