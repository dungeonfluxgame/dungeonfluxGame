use std::time::{Duration, Instant};

use serde_json::json;

use df_battle_dice::FakeTumbler;
use df_battle_dice::playback::pose_at;
use df_battle_dice::solids::Solid;
use df_battle_script::FeedEvent;
use df_battlefield::dice_moment::moment_ms;
use df_battlefield::dice_roll::{ChipTone, NaturalRoll, RollKind, RollMode, RollOutcome};

use crate::dice::{CaptionHold, DiceHold, DicePoll, DiceThrows, MOST_ROLLS, explained_rolls};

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

#[test]
fn an_interrupt_marks_only_its_own_attack_and_keeps_the_lower_face() {
    let mut strike = advantage_attack(7);
    strike.payload["roll_mode"] = json!("disadvantage");
    strike.payload["advantage"] = json!([]);
    strike.payload["disadvantage"] = json!(["poisoned"]);
    strike.payload["kept"] = json!(4);
    strike.payload["total"] = json!(11);
    strike.payload["critical"] = json!(false);
    strike.payload["hit"] = json!(false);
    let events = [
        event(
            5,
            "opportunity_attack",
            json!({"reactor":"vex", "target":"goblin_2"}),
        ),
        event(6, "draw", json!({})),
        strike,
        advantage_attack(8),
    ];
    let rolls = DiceThrows::new().rolls(&events, &name_of, &no_maximum);
    assert_eq!(rolls[0].mode, RollMode::Disadvantage);
    assert_eq!(rolls[0].throw.as_ref().unwrap().dice.len(), 2);
    assert!(rolls[0].dice[0].kept && !rolls[0].dice[1].kept);
    assert_eq!(rolls[0].chips[0].text, "Opportunity attack");
    assert!(
        rolls[1]
            .chips
            .iter()
            .all(|c| c.text != "Opportunity attack")
    );
}

#[test]
fn mixed_save_modes_keep_the_two_faces_together_and_one_shared_impact() {
    let mut feed = acid_splash();
    feed[1].payload["mode"] = json!("advantage");
    feed[1].payload["faces"] = json!([3, 16]);
    feed[2].payload["mode"] = json!("disadvantage");
    feed[2].payload["faces"] = json!([8, 19]);
    let rolls = DiceThrows::new().rolls(&feed, &name_of, &no_maximum);
    assert_eq!(rolls[0].dice.len(), 5);
    assert_eq!(rolls.iter().filter(|r| r.moment_ms > 0).count(), 2);
    let detail = rolls[2].detail.as_deref().unwrap();
    assert!(
        detail.contains("Adv 16") && detail.contains("Dis 8"),
        "{detail}"
    );
}

fn advantage_attack(seq: u64) -> FeedEvent {
    event(
        seq,
        "attack_roll",
        json!({
            "attacker": "vex", "target": "goblin_2", "name": "Shortbow", "mode": "ranged",
            "faces": [4, 20], "kept": 20, "roll_mode": "advantage",
            "advantage": ["unseen_attacker"], "disadvantage": [], "bonus": 5, "bless": 2,
            "bane": 0, "exhaustion_penalty": 0, "cover": "three_quarters", "cover_bonus": 5,
            "shield_bonus": 5, "shield": true, "ac": 15, "total": 27,
            "hit": true, "critical": true, "bonus_features": 0
        }),
    )
}

#[test]
fn a_named_style_comes_from_the_reported_feature_not_the_amount() {
    for (notes, expected) in [
        (json!(["archery"]), "+2 Archery"),
        (json!([]), "+2 features"),
    ] {
        let mut event = advantage_attack(7);
        event.payload["notes"] = notes;
        event.payload["bonus_features"] = json!(2);
        let rolls = explained_rolls(&[event], &name_of, &no_maximum);
        assert_eq!(rolls[0].chips[1].text, expected);
    }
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
            "Three-quarters cover: +5 AC for Goblin 2",
            "Goblin 2 casts Shield: +5 AC"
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
            json!({ "target": "goblin_2", "source": "vex", "critical": true, "total": 9,
                "hp_before": 11, "hp_after": 2, "max": 11,
                "parts": [{ "dice": "1d6", "faces": [6], "bonus": 3, "total": 9,
                    "type": "piercing", "taken": 9, "doubled": true }] }),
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
                "result": "critical_failure", "failures_added": 2, "successes": 0, "failures": 2,
                "mode": "normal" }),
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
    assert_eq!(damage.chips[0].text, "Critical hit: damage dice doubled");
    let health = damage.health.as_ref().unwrap();
    assert_eq!((health.before, health.after, health.maximum), (11, 2, 11));
    let save = &rolls[1];
    assert_eq!(save.headline, "Goblin 2 makes a Dexterity saving throw");
    assert_eq!(save.need.as_ref().unwrap().from, "Vex's Fireball DC");
    assert_eq!(save.outcome, Some(RollOutcome::Failed));
    assert_eq!(save.margin, Some(-2));
    assert_eq!(rolls[2].natural, Some(NaturalRoll::One));
    assert_eq!(rolls[2].outcome, Some(RollOutcome::Failure));
    assert!(
        rolls[2]
            .chips
            .iter()
            .any(|chip| chip.text == "A 1 counts as 2 failures")
    );
    assert_eq!(rolls[2].need.as_ref().map(|need| need.number), Some(10));
}

#[test]
fn an_opening_initiative_is_one_throw_with_a_die_per_roller() {
    let roller = |seq: u64, who: &str, face: u64, bonus: i64| {
        event(
            seq,
            "initiative",
            json!({ "who": who, "faces": [face], "kept": face, "bonus": bonus,
                "total": face as i64 + bonus, "mode": "normal", "detail": "highest acts first" }),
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
    assert_eq!(rolls[0].detail.as_deref(), Some("highest acts first"));
}

#[test]
fn thrown_rolls_rest_on_their_values_and_carry_their_timing() {
    let throws = DiceThrows::new();
    let feed: Vec<FeedEvent> = (1..=12).map(advantage_attack).collect();
    let rolls = throws.rolls(&feed, &name_of, &no_maximum);
    assert_eq!(rolls.len(), MOST_ROLLS);
    assert_eq!(rolls[0].seq, 5);
    let roll = &rolls[0];
    let seeded = roll.throw.as_ref().unwrap();
    assert_eq!(seeded.dice.len(), 2);
    // The server sends no tracks: the page tumbles the seeded throw itself.
    assert!(seeded.needs_tumble());
    assert!(seeded.dice.iter().all(|die| die.frames.is_empty()));
    let thrown = &seeded.materialize_with(&FakeTumbler).unwrap();
    assert_eq!(thrown.settle_ms, seeded.settle_ms);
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
fn a_linked_hit_does_not_hold_the_turn_for_two_full_cards() {
    let rolls = DiceThrows::new().rolls(
        &[
            advantage_attack(3),
            event(
                5,
                "damage",
                json!({
                    "target":"goblin_2","source":"vex","critical":true,"total":9,
                    "hp_before":11,"hp_after":2,"max":11,
                    "parts":[{"dice":"1d6","faces":[6],"bonus":3,"total":9,
                        "type":"piercing","taken":9,"doubled":true}]
                }),
            ),
        ],
        &name_of,
        &no_maximum,
    );
    assert_eq!(rolls.len(), 2);
    let legacy = rolls
        .iter()
        .map(|r| moment_ms(r.kind, r.settle_ms))
        .sum::<u32>();
    let (count, ms) = DiceHold::default().note(&rolls, Instant::now()).unwrap();
    assert_eq!(count, 2);
    assert!(ms + 2000 < legacy, "{ms} vs {legacy}");
}

fn acid_splash() -> Vec<FeedEvent> {
    let save = |seq, who: &str, face: i64, bonus: i64| {
        event(
            seq,
            "saving_throw",
            json!({
                "source":"sable", "reason":"acid_splash", "who":who, "dc":16, "ability":"dex",
                "faces":[face], "kept":face, "bonus":bonus, "total":face+bonus,
                "success":face+bonus>=16
            }),
        )
    };
    let hit = |seq, target: &str, before: i64| {
        event(
            seq,
            "damage",
            json!({
                "source":"sable", "target":target, "cause":"spell", "total":5,
                "hp_before":before,"hp_after":before-5,
                "parts":[{"dice":"1d6","faces":[5],"type":"acid"}]
            }),
        )
    };
    vec![
        event(
            44,
            "spell_cast",
            json!({
                "caster":"sable", "name":"Acid Splash", "spell":"acid_splash",
                "area":{"shape":"sphere"}
            }),
        ),
        save(45, "Kaelen", 16, 0),
        save(46, "Wren", 8, -1),
        hit(47, "Wren", 38),
        save(48, "Maren", 4, 2),
        hit(49, "Maren", 80),
    ]
}

#[test]
fn acid_splash_reveals_both_defenders_damage_at_the_same_contact() {
    use df_battlefield::dice_moment::{DicePace, DiceQueue, outcome_at};

    let rolls = DiceThrows::new().rolls(&acid_splash(), &name_of, &no_maximum);
    assert_eq!(rolls.len(), 5);
    assert!(rolls.iter().all(|r| r.area_cast == Some(44)));
    assert_eq!(
        rolls[0]
            .dice
            .iter()
            .map(|die| die.value)
            .collect::<Vec<_>>(),
        [16, 8, 4]
    );
    assert!(rolls[2].chips.iter().any(|c| c.text.contains("No damage")));
    assert_eq!(rolls[0].outcome, Some(RollOutcome::Saved));
    assert_eq!(rolls[2].dice.len(), 1);
    assert_eq!(rolls[2].dice[0].value, 5);
    for (i, who, after) in [(2, "Wren", 33), (4, "Maren", 75)] {
        assert_eq!(rolls[i].target.as_deref(), Some(who));
        assert_eq!(rolls[i].health.as_ref().unwrap().after, after);
    }
    let now = Instant::now();
    let mut hold = DiceHold::default();
    let (count, ms) = hold.note(&rolls, now).unwrap();
    assert_eq!(count, 2);
    assert_eq!(ms, rolls[0].moment_ms + rolls[2].moment_ms);
    assert!(ms < 4000);
    assert_eq!(hold.note(&rolls, now), None);

    let mut queue = DiceQueue::default();
    queue.offer(&rolls, 0.);
    queue.offer(&rolls, 20.);
    assert_eq!(queue.waiting(), 2);
    queue.advance(30., &|_| None);
    let save = queue.playing().unwrap();
    assert_eq!(save.pace, DicePace::Hit);
    let verdict = save.started_ms + f64::from(save.times.reveal_ms);
    let impact = verdict + 510.;
    queue.land_damage(44, true, impact - 120.);
    queue.land_damage(44, false, impact);
    queue.land_damage(44, true, impact - 120.);
    for seq in [47, 49] {
        assert_eq!(outcome_at(&queue.reveals(30.), seq), Some(impact));
    }
    queue.advance(verdict + 12., &|_| None);
    let damage = queue.playing().unwrap();
    assert_eq!(damage.pace, DicePace::AreaDamage);
    assert_eq!(damage.started_ms, verdict);
    assert_eq!(damage.times.throw_ms, 0.);
    assert_eq!(
        damage.started_ms + f64::from(damage.times.reveal_ms),
        impact
    );
    assert_eq!(queue.waiting(), 0);

    queue.restart(impact);
    queue.offer_first(&rolls, &|_| false, impact);
    queue.offer(&rolls, impact + 1.);
    assert_eq!(queue.waiting(), 0);
}

#[test]
fn acid_splash_preserves_neighbouring_rolls_on_a_late_poll() {
    use df_battlefield::dice_moment::{DicePace, DiceQueue, pace_in};
    let mut feed = (39..44).map(advantage_attack).collect::<Vec<_>>();
    feed.extend(acid_splash());
    feed.push(advantage_attack(50));
    let rolls = DiceThrows::new().rolls(&feed, &name_of, &no_maximum);
    assert_eq!(rolls.first().unwrap().seq, 39);
    assert_eq!(rolls.last().unwrap().seq, 50);
    assert_eq!(rolls.iter().filter(|r| r.moment_ms > 0).count(), MOST_ROLLS);
    let mut queue = DiceQueue::default();
    queue.offer_first(&rolls[..5], &|_| false, 0.);
    queue.offer(&rolls, 10.);
    assert_eq!(queue.waiting(), 3);
    let verdict = queue.reveals(10.)[0].1;
    queue.land_damage(44, true, verdict);
    queue.land_damage(44, false, verdict + 120.);
    assert_eq!(queue.reveals(10.)[1], (47, verdict + 120.));
    assert_eq!(queue.reveals(10.)[2].0, 50);
    assert_eq!(pace_in(&rolls, rolls.len() - 1), DicePace::Full);

    // A single target keeps its existing save-to-damage pair.
    let mut single = acid_splash();
    single.remove(1);
    single.truncate(3);
    let rolls = DiceThrows::new().rolls(&single, &name_of, &no_maximum);
    assert!(rolls.iter().all(|r| r.area_cast.is_none()));
    assert_eq!(pace_in(&rolls, 0), DicePace::Hit);
    assert!(matches!(
        pace_in(&rolls, 1),
        DicePace::DamageAfterHit { .. }
    ));
}

#[test]
fn acid_splash_keeps_unrelated_saves_separate_and_never_invents_damage() {
    let mut feed = acid_splash();
    feed.truncate(3);
    feed[2].payload["success"] = json!(true);
    feed[2].payload["total"] = json!(17);
    let rolls = DiceThrows::new().rolls(&feed, &name_of, &no_maximum);
    assert_eq!(rolls[0].dice.len(), 2);
    assert_eq!(rolls[1].moment_ms, 0);
    assert_eq!(
        rolls[0].moment_ms,
        moment_ms(RollKind::SavingThrow, rolls[0].settle_ms)
    );
    feed[2].payload["source"] = json!("other");
    let rolls = DiceThrows::new().rolls(&feed, &name_of, &no_maximum);
    assert!(
        rolls
            .iter()
            .all(|r| r.area_cast.is_none() && r.moment_ms > 0)
    );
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
fn resuming_after_a_turn_marker_never_recounts_old_rolls() {
    let mut hold = DiceHold::default();
    let start = Instant::now();
    hold.clear_to(213);
    let old = thrown_attack(209, 3000);
    assert_eq!(hold.note(std::slice::from_ref(&old), start), None);
    assert_eq!(
        hold.note(&[old, thrown_attack(215, 1500)], start),
        Some((1, 1500))
    );
}

#[test]
fn initiative_rolls_are_left_to_the_openings_hold() {
    let mut roll = thrown_attack(3, 5000);
    roll.kind = df_battlefield::dice_roll::RollKind::Initiative;
    let mut hold = DiceHold::default();
    assert_eq!(hold.note(&[roll], Instant::now()), None);
}

#[test]
fn a_dm_line_holds_the_ticks_from_the_dice_hold_s_end_for_its_caption() {
    let now = Instant::now();
    let dice_until = now + Duration::from_millis(4000);
    let mut hold = CaptionHold::default();
    assert!(hold.note(3, 7500, Some(dice_until), now));
    assert!(!hold.note(3, 7500, Some(dice_until), now), "once a line");
    let end = dice_until + Duration::from_millis(7500);
    assert_eq!(hold.poll(end - Duration::from_millis(1)), DicePoll::Held);
    assert_eq!(hold.poll(end), DicePoll::Resumed);
    // With no dice playing it holds from now.
    assert!(hold.note(4, 2000, None, end));
    assert_eq!(
        hold.poll(end + Duration::from_millis(2000)),
        DicePoll::Resumed
    );
    hold.clear();
    assert_eq!(hold.poll(end), DicePoll::Free);
}

#[test]
fn a_hold_paused_longer_than_it_lasts_never_ends_while_paused_and_keeps_what_it_had_left() {
    let now = Instant::now();
    let ms = |ms: u64| Duration::from_millis(ms);
    // A 3 s caption hold, paused 1 s in for 10 s, polled every 100 ms through the pause.
    let mut hold = CaptionHold::default();
    assert!(hold.note(5, 3000, None, now));
    hold.freeze(now + ms(1000));
    for step in 0..=100 {
        assert_eq!(
            hold.poll(now + ms(1000 + step * 100)),
            DicePoll::Held,
            "a paused hold neither runs out nor ends"
        );
    }
    assert_eq!(hold.thaw(now + ms(11_000)), ms(10_000));
    // 2 s were left when it paused, and the 1 s it had run is given back: the page may not have
    // shown the caption yet.
    assert_eq!(hold.poll(now + ms(13_999)), DicePoll::Held);
    assert_eq!(hold.poll(now + ms(14_000)), DicePoll::Resumed);

    // The dice hold alike, and one cleared while paused (a seek) stays paused.
    let mut dice = DiceHold::default();
    dice.freeze(now);
    dice.clear_to(9);
    assert_eq!(dice.poll(now + ms(50_000)), DicePoll::Free);
    assert_eq!(dice.thaw(now + ms(60_000)), ms(60_000));
}

#[test]
fn a_pause_before_the_page_shows_the_tray_still_leaves_the_whole_hold_after_the_resume() {
    let start = Instant::now();
    let ms = |ms: u64| Duration::from_millis(ms);
    let roll = thrown_attack;
    // A javelin's 3 s tray, held from the tick at 0; the page would show it at 600 ms, but the
    // battle pauses at 450 ms (before it shows) for 17 s.
    let mut dice = DiceHold::default();
    assert_eq!(dice.note(&[roll(4, 3000)], start), Some((1, 3000)));
    dice.freeze(start + ms(450));
    let resume = start + ms(17_450);
    assert_eq!(dice.thaw(resume), ms(17_000));
    // The page plays the whole tray after the resume: the next turn waits for all 3 s of it.
    assert_eq!(dice.poll(resume + ms(2_999)), DicePoll::Held);
    assert_eq!(dice.poll(resume + ms(3_000)), DicePoll::Resumed);

    // A pause late in a long hold gives back at most the page's lag, and only once: a second
    // pause after the resume gives back nothing more.
    let mut late = DiceHold::default();
    late.note(&[roll(7, 6000)], start);
    late.freeze(start + ms(5000));
    late.thaw(start + ms(6000));
    // 1 s was left, and 2 s (HOLD_PAGE_LAG_MS) are given back.
    assert_eq!(late.until(), Some(start + ms(9000)));
    late.freeze(start + ms(6500));
    late.thaw(start + ms(7500));
    assert_eq!(late.until(), Some(start + ms(10_000)));
    assert_eq!(late.poll(start + ms(9_999)), DicePoll::Held);
    assert_eq!(late.poll(start + ms(10_000)), DicePoll::Resumed);
}

#[test]
fn a_reason_given_twice_shows_once() {
    let mut attack = advantage_attack(7);
    attack.payload["advantage"] = json!(["guided", "guided", "unseen_attacker"]);
    let rolls = explained_rolls(&[attack], &name_of, &no_maximum);
    let notes: Vec<&str> = rolls[0]
        .chips
        .iter()
        .map(|chip| chip.text.as_str())
        .filter(|text| text.starts_with("Advantage"))
        .collect();
    assert_eq!(notes, ["Advantage: Guided", "Advantage: Unseen Attacker"]);
}
