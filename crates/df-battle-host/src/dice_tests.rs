use std::sync::Arc;
use std::time::{Duration, Instant};

use df_battle_dice::FakeTumbler;
use df_battle_dice::playback::pose_at;
use df_battle_dice::solids::Solid;
use df_battle_script::FeedEvent;
use df_battlefield::dice_moment::moment_ms;
use df_battlefield::dice_roll::{ChipTone, NaturalRoll, RollKind, RollMode, RollOutcome};
use serde_json::json;

use crate::dice::{DiceHold, DicePoll, DiceThrows, MOST_ROLLS, explained_rolls};

fn event(seq: u64, name: &str, payload: serde_json::Value) -> FeedEvent {
    FeedEvent {
        seq,
        name: name.to_owned(),
        payload,
    }
}

fn name_of(id: &str) -> String {
    match id {
        "vex" => "Vex".to_owned(),
        "goblin_2" => "Goblin 2".to_owned(),
        other => other.to_owned(),
    }
}

fn no_maximum(_: &str) -> Option<i64> {
    None
}

fn advantage_attack(seq: u64) -> FeedEvent {
    event(
        seq,
        "attack_roll",
        json!({
            "attacker": "vex", "target": "goblin_2", "name": "Shortbow", "mode": "ranged",
            "faces": [4, 20], "kept": 20, "roll_mode": "advantage",
            "advantage": ["unseen_attacker"], "disadvantage": [], "bonus": 5, "bless": 2,
            "bane": 0, "exhaustion_penalty": 0, "cover": "half", "ac": 15, "total": 27,
            "hit": true, "critical": true, "bonus_features": 0
        }),
    )
}

#[test]
fn an_attack_roll_is_explained_in_words_with_its_kept_die_and_modifiers() {
    let rolls = explained_rolls(&[advantage_attack(7)], &name_of, &no_maximum);
    let roll = &rolls[0];
    assert_eq!(roll.kind, RollKind::Attack);
    assert_eq!(roll.headline, "Vex attacks Goblin 2");
    assert_eq!(roll.detail.as_deref(), Some("with Shortbow"));
    let need = roll.need.as_ref().unwrap();
    assert_eq!((need.number, need.reaching.as_str()), (15, "to hit"));
    assert_eq!(need.from, "Goblin 2's AC");
    assert_eq!(roll.mode, RollMode::Advantage);
    assert_eq!(roll.dice.len(), 2);
    assert!(!roll.dice[0].kept && roll.dice[1].kept);
    let texts: Vec<&str> = roll.chips.iter().map(|chip| chip.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "+5 Shortbow",
            "Bless +2",
            "Advantage: Unseen Attacker",
            "Half cover: +2 AC for Goblin 2"
        ]
    );
    assert_eq!(roll.chips[3].tone, ChipTone::Note);
    assert_eq!(roll.natural, Some(NaturalRoll::Twenty));
    assert_eq!(roll.outcome, Some(RollOutcome::CriticalHit));
    assert_eq!(roll.margin, Some(12));
}

#[test]
fn damage_saves_checks_and_death_saves_are_rolls_and_other_events_are_not() {
    let events = [
        event(1, "move", json!({ "who": "vex" })),
        event(
            2,
            "damage",
            json!({ "target": "goblin_2", "source": "vex", "critical": false, "total": 9,
                "hp_before": 11, "hp_after": 2, "max": 11,
                "parts": [{ "dice": "1d6", "faces": [6], "bonus": 3, "total": 9,
                    "type": "piercing", "taken": 9 }] }),
        ),
        event(
            3,
            "saving_throw",
            json!({ "who": "goblin_2", "ability": "dex", "dc": 13, "faces": [9], "kept": 9,
                "mode": "normal", "bonus": 2, "total": 11, "success": false,
                "spell": "fireball", "source": "vex" }),
        ),
        event(
            4,
            "death_save",
            json!({ "who": "vex", "faces": [1], "kept": 1, "dc": 10,
                "result": "critical_failure", "successes": 0, "failures": 2, "mode": "normal" }),
        ),
        event(
            5,
            "damage",
            json!({ "target": "vex", "total": 3, "parts": [{ "total": 3 }] }),
        ),
    ];
    let rolls = explained_rolls(&events, &name_of, &no_maximum);
    let kinds: Vec<RollKind> = rolls.iter().map(|roll| roll.kind).collect();
    assert_eq!(
        kinds,
        [RollKind::Damage, RollKind::SavingThrow, RollKind::DeathSave]
    );
    let damage = &rolls[0];
    assert_eq!(damage.headline, "Vex deals damage to Goblin 2");
    assert_eq!(damage.dice[0].sides, 6);
    let health = damage.health.as_ref().unwrap();
    assert_eq!((health.before, health.after, health.maximum), (11, 2, 11));
    let save = &rolls[1];
    assert_eq!(save.headline, "Goblin 2 makes a Dexterity saving throw");
    assert_eq!(save.need.as_ref().unwrap().from, "Vex's Fireball DC");
    assert_eq!(save.outcome, Some(RollOutcome::Failed));
    assert_eq!(save.margin, Some(-2));
    assert_eq!(rolls[2].natural, Some(NaturalRoll::One));
    assert_eq!(rolls[2].outcome, Some(RollOutcome::Failure));
}

#[test]
fn an_opening_initiative_is_one_throw_with_a_die_per_roller() {
    let roller = |seq: u64, who: &str, face: u64, bonus: i64| {
        event(
            seq,
            "initiative",
            json!({ "who": who, "faces": [face], "kept": face, "bonus": bonus,
                "total": face as i64 + bonus, "mode": "normal" }),
        )
    };
    let events = [
        roller(1, "vex", 17, 3),
        roller(2, "goblin_2", 9, 2),
        event(3, "round_start", json!({ "round": 1 })),
        roller(4, "vex", 5, 3),
    ];
    let rolls = explained_rolls(&events, &name_of, &no_maximum);
    assert_eq!(rolls.len(), 2);
    assert_eq!(rolls[0].seq, 1);
    assert_eq!(rolls[0].dice.len(), 2);
    assert_eq!(rolls[0].dice[1].roller.as_deref(), Some("goblin_2"));
    assert_eq!(rolls[0].dice[1].total, Some(11));
}

#[test]
fn thrown_rolls_rest_on_their_values_and_carry_their_timing() {
    let throws = DiceThrows::new(Arc::new(FakeTumbler));
    let feed: Vec<FeedEvent> = (1..=12).map(advantage_attack).collect();
    let rolls = throws.rolls(&feed, &name_of, &no_maximum);
    assert_eq!(rolls.len(), MOST_ROLLS);
    assert_eq!(rolls[0].seq, 5);
    let roll = &rolls[0];
    let thrown = roll.throw.as_ref().unwrap();
    assert_eq!(thrown.dice.len(), 2);
    for die in &roll.dice {
        let track = &thrown.dice[die.tracks[0]];
        let rest = pose_at(track, f32::MAX).unwrap();
        let solid = Solid::of(track.kind);
        assert_eq!(
            u32::from(track.labels[solid.reading_index(rest.rotation)]),
            die.value
        );
    }
    assert_eq!(roll.settle_ms, thrown.settle_ms);
    assert_eq!(roll.moment_ms, moment_ms(RollKind::Attack, roll.settle_ms));
    // The same feed read again gives the same throws.
    assert_eq!(throws.rolls(&feed, &name_of, &no_maximum), rolls);
}

fn thrown_attack(seq: u64, moment_ms: u32) -> df_battlefield::dice_roll::RollView {
    let mut roll = explained_rolls(&[advantage_attack(seq)], &name_of, &no_maximum).remove(0);
    roll.moment_ms = moment_ms;
    roll
}

#[test]
fn a_tick_with_rolls_holds_the_next_paced_tick_for_their_dice_moments() {
    let start = Instant::now();
    let mut hold = DiceHold::default();
    let rolls = [thrown_attack(3, 4000), thrown_attack(4, 2500)];
    assert_eq!(hold.note(&rolls, start), Some((2, 6500)));
    assert_eq!(
        hold.poll(start + Duration::from_millis(6499)),
        DicePoll::Held
    );
    assert_eq!(
        hold.poll(start + Duration::from_millis(6500)),
        DicePoll::Resumed
    );
    assert_eq!(
        hold.poll(start + Duration::from_millis(6600)),
        DicePoll::Free
    );
}

#[test]
fn a_tick_without_new_rolls_does_not_hold() {
    let start = Instant::now();
    let mut hold = DiceHold::default();
    assert_eq!(hold.note(&[], start), None);
    assert_eq!(hold.poll(start), DicePoll::Free);
    let rolls = [thrown_attack(3, 1000)];
    assert!(hold.note(&rolls, start).is_some());
    // The same roll seen again on the next tick is not counted twice.
    assert_eq!(hold.note(&rolls, start + Duration::from_secs(2)), None);
    // A restarted battle numbers its rolls from the start again.
    hold.clear();
    assert!(hold.note(&rolls, start).is_some());
}

#[test]
fn initiative_rolls_are_left_to_the_openings_hold() {
    let mut roll = thrown_attack(3, 5000);
    roll.kind = df_battlefield::dice_roll::RollKind::Initiative;
    let mut hold = DiceHold::default();
    assert_eq!(hold.note(&[roll], Instant::now()), None);
}
