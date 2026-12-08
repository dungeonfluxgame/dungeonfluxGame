use crate::intro::{
    ANNOUNCE_MS, Beat, CARD_MS_LONGEST, CARD_MS_SHORTEST, IntroCard, ORDER_MS, THROW_MS, TITLE_MS,
    VERSUS_MS, beat_at, card_ms, hold_ms, plan,
};
use crate::wire::{CreatureSize, Side};

fn card(side: Side, title: &str) -> IntroCard {
    IntroCard {
        side,
        members: vec![title.to_lowercase()],
        title: title.to_owned(),
        kind: "goblin".to_owned(),
        size: CreatureSize::Small,
        line: "Goblin Warrior, Challenge 1/4".to_owned(),
        flavour: None,
        hit_points: 10,
        armour_class: Some(15),
        speed_ft: Some(30),
    }
}

#[test]
fn the_versus_beat_stands_between_the_heroes_cards_and_the_foes() {
    let cards = [
        card(Side::Heroes, "Brannoch"),
        card(Side::Heroes, "Ilsa"),
        card(Side::Enemies, "Goblin"),
    ];
    let beats: Vec<Beat> = plan(&cards, THROW_MS).iter().map(|at| at.beat).collect();
    assert_eq!(
        beats,
        [
            Beat::Title,
            Beat::Card(0),
            Beat::Card(1),
            Beat::Versus,
            Beat::Card(2),
            Beat::Throw,
            Beat::Order,
            Beat::Announce
        ]
    );
}

#[test]
fn one_side_alone_has_no_versus_beat() {
    let cards = [card(Side::Enemies, "Goblin"), card(Side::Enemies, "Wolf")];
    assert!(
        plan(&cards, THROW_MS)
            .iter()
            .all(|at| at.beat != Beat::Versus)
    );
}

#[test]
fn beats_follow_one_another_and_the_hold_is_their_end() {
    let cards = [
        card(Side::Heroes, "Brannoch"),
        card(Side::Enemies, "Goblin"),
    ];
    let beats = plan(&cards, THROW_MS);
    for pair in beats.windows(2) {
        assert_eq!(pair[0].end_ms(), pair[1].start_ms);
    }
    assert_eq!(
        hold_ms(&cards, THROW_MS),
        TITLE_MS + 2 * CARD_MS_LONGEST + VERSUS_MS + THROW_MS + ORDER_MS + ANNOUNCE_MS
    );
}

#[test]
fn a_card_stays_readable_however_many_there_are() {
    assert_eq!(card_ms(1), CARD_MS_LONGEST);
    assert_eq!(card_ms(40), CARD_MS_SHORTEST);
    assert!((CARD_MS_SHORTEST..=CARD_MS_LONGEST).contains(&card_ms(5)));
}

#[test]
fn a_usual_opening_lasts_ten_to_fifteen_seconds() {
    let cards = [
        card(Side::Heroes, "Brannoch"),
        card(Side::Heroes, "Ilsa"),
        card(Side::Enemies, "Goblin"),
        card(Side::Enemies, "Wolf"),
    ];
    let hold = hold_ms(&cards, THROW_MS);
    assert!((10_000..=15_000).contains(&hold), "hold {hold} ms");
}

#[test]
fn the_beat_playing_is_found_by_the_time_into_the_opening() {
    let cards = [card(Side::Heroes, "Brannoch")];
    let beats = plan(&cards, THROW_MS);
    let (beat, progress) = beat_at(&beats, f64::from(TITLE_MS) + 800.0).expect("a beat");
    assert_eq!(beat.beat, Beat::Card(0));
    assert!((progress - 0.5).abs() < 1e-9);
    assert_eq!(beat_at(&beats, f64::from(hold_ms(&cards, THROW_MS))), None);
}

#[test]
fn a_longer_throw_lengthens_the_hold_by_as_much() {
    let cards = [card(Side::Heroes, "Brannoch")];
    assert_eq!(
        hold_ms(&cards, THROW_MS + 500),
        hold_ms(&cards, THROW_MS) + 500
    );
}
