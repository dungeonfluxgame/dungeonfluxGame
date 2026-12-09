use df_battle_dice::wire::{DiceThrowView, DieKind, DieTrackView};

use crate::dice_moment::{
    DicePace, DiceQueue, decided_by, delivering_attack, last_reveal, moment_ms, moment_times,
    outcome_at, pace_of, told_by,
};
use crate::dice_roll::{RollKind, RollMode, RollView, RolledDie};
use crate::turn_order_tests::{battle, combatant};
use crate::wire::{CueKind, CueView, FeedLine, Side, VfxPhase};

fn track(frames: usize) -> DieTrackView {
    DieTrackView {
        kind: DieKind::D20,
        value: 14,
        labels: (1..=20).collect(),
        frames: vec![[0; 7]; frames],
    }
}

pub(crate) fn roll(seq: u64, kind: RollKind, rollers: &[&str]) -> RollView {
    let throw = DiceThrowView {
        dice: rollers.iter().map(|_| track(61)).collect(),
        settle_ms: 1000,
    };
    RollView {
        seq,
        kind,
        roller: Some("vex".to_owned()),
        target: None,
        headline: "Vex attacks Goblin 2".to_owned(),
        detail: None,
        need: None,
        mode: RollMode::Normal,
        dice: rollers
            .iter()
            .enumerate()
            .map(|(index, roller)| RolledDie {
                sides: 20,
                value: 14,
                kept: true,
                roller: Some((*roller).to_owned()),
                bonus: Some(2),
                total: Some(16),
                tracks: vec![index],
            })
            .collect(),
        chips: Vec::new(),
        total: 16,
        natural: None,
        outcome: None,
        margin: None,
        health: None,
        throw: Some(throw),
        settle_ms: 1000,
        moment_ms: moment_ms(kind, 1000),
    }
}

#[test]
fn an_attack_moment_lasts_long_enough_to_read_but_not_longer_than_four_seconds() {
    let full = moment_times(DicePace::Full, 1000);
    assert!((2500.0..=4000.0).contains(&full.end_ms), "{full:?}");
    let quick = moment_times(DicePace::Quick, 1000);
    assert!(quick.end_ms < full.end_ms);
    assert!(
        full.reveal_ms > full.throw_ms + 1000.0,
        "the last tumble is slowed"
    );
    assert_eq!(quick.reveal_ms, quick.throw_ms + 1000.0);
    assert!(
        full.leave_ms - full.stamp_ms >= 800.0,
        "the stamp is held to be read"
    );
}

#[test]
fn the_track_plays_in_real_time_then_slowed_then_rests() {
    let times = moment_times(DicePace::Full, 1000);
    assert_eq!(times.track_ms(times.throw_ms + 500.0), 500.0);
    let slowed = times.track_ms(times.throw_ms + 800.0);
    assert!(slowed > 700.0 && slowed < 800.0, "{slowed}");
    assert!((times.track_ms(times.reveal_ms) - 1000.0).abs() < 0.5);
    assert!(times.breath_share(times.throw_ms + 100.0) == 0.0);
    assert!(times.breath_share((times.reveal_ms + times.throw_ms + 700.0) / 2.0) > 0.0);
}

#[test]
fn moments_queue_one_after_another_and_never_overlap() {
    let mut queue = DiceQueue::default();
    queue.offer(
        &[
            roll(3, RollKind::Attack, &["vex"]),
            roll(4, RollKind::Damage, &["vex"]),
        ],
        0.0,
    );
    queue.advance(0.0, &|_| None);
    assert_eq!(queue.playing().unwrap().roll.seq, 3);
    let first_end = f64::from(queue.playing().unwrap().times.end_ms);
    queue.advance(first_end - 1.0, &|_| None);
    assert_eq!(queue.playing().unwrap().roll.seq, 3);
    queue.advance(first_end, &|_| None);
    assert_eq!(queue.playing().unwrap().roll.seq, 4);
    assert_eq!(queue.playing().unwrap().pace, DicePace::Quick);
    // The same view read again queues nothing twice.
    queue.offer(
        &[
            roll(3, RollKind::Attack, &["vex"]),
            roll(4, RollKind::Damage, &["vex"]),
        ],
        10.0,
    );
    assert_eq!(queue.waiting(), 0);
    let phases: Vec<VfxPhase> = queue.take_log().iter().map(|entry| entry.phase).collect();
    assert!(phases.contains(&VfxPhase::Settle));
    assert!(phases.contains(&VfxPhase::Reveal));
    assert_eq!(
        phases
            .iter()
            .filter(|phase| **phase == VfxPhase::Start)
            .count(),
        2
    );
}

#[test]
fn a_backlog_hurries_full_moments_and_drops_the_oldest() {
    let mut queue = DiceQueue::default();
    let rolls: Vec<RollView> = (1..=10)
        .map(|seq| roll(seq, RollKind::Attack, &["vex"]))
        .collect();
    queue.offer(&rolls, 0.0);
    assert_eq!(queue.waiting(), 6);
    queue.advance(0.0, &|_| None);
    assert_eq!(queue.playing().unwrap().pace, DicePace::Quick);
    assert_eq!(queue.playing().unwrap().roll.seq, 5);
}

#[test]
fn a_held_kind_waits_until_released_and_others_play_meanwhile() {
    let mut queue = DiceQueue::default();
    queue.hold_kind(RollKind::Initiative);
    queue.offer(
        &[roll(
            1,
            RollKind::Initiative,
            &["vex", "goblin_1", "goblin_2"],
        )],
        0.0,
    );
    queue.advance(5.0, &|_| None);
    assert!(queue.playing().is_none());
    queue.release_kind(RollKind::Initiative, 100.0);
    let playing = queue.playing().unwrap();
    assert_eq!(playing.pace, DicePace::Compact);
    assert_eq!(pace_of(RollKind::Initiative), DicePace::Compact);
}

#[test]
fn each_die_is_reported_once_at_rest_with_its_roller_and_place() {
    let mut queue = DiceQueue::default();
    queue.offer(&[roll(1, RollKind::Initiative, &["vex", "goblin_1"])], 0.0);
    queue.advance(0.0, &|_| None);
    let times = queue.playing().unwrap().times;
    queue.advance(f64::from(times.throw_ms) + 500.0, &|_| Some([1.0, 2.0]));
    assert!(queue.take_settled().is_empty());
    queue.advance(f64::from(times.reveal_ms), &|index| {
        Some([index as f32, 7.0])
    });
    let settled = queue.take_settled();
    assert_eq!(settled.len(), 2);
    assert_eq!(settled[1].roller.as_deref(), Some("goblin_1"));
    assert_eq!(settled[1].at_css, [1.0, 7.0]);
    assert_eq!(settled[0].total, 16);
    queue.advance(f64::from(times.reveal_ms) + 10.0, &|_| None);
    assert!(queue.take_settled().is_empty());
}

#[test]
fn a_restarted_battle_drops_what_waits() {
    let mut queue = DiceQueue::default();
    queue.offer(
        &[
            roll(40, RollKind::Attack, &["vex"]),
            roll(41, RollKind::Attack, &["vex"]),
        ],
        0.0,
    );
    queue.offer(&[roll(2, RollKind::Attack, &["vex"])], 5.0);
    assert_eq!(queue.waiting(), 1);
}

#[test]
fn a_page_opened_mid_fight_passes_over_older_rolls_but_keeps_the_openings_throw() {
    let mut queue = DiceQueue::default();
    let rolls = [
        roll(2, RollKind::Initiative, &["vex", "goblin_1"]),
        roll(5, RollKind::Attack, &["vex"]),
        roll(6, RollKind::Damage, &["vex"]),
    ];
    queue.offer_first(&rolls, &|roll| roll.kind == RollKind::Initiative, 0.0);
    assert_eq!(queue.waiting(), 1);
    queue.offer(&rolls, 1.0);
    assert_eq!(queue.waiting(), 1, "older rolls are not taken again");
    queue.offer(&[roll(7, RollKind::Attack, &["vex"])], 2.0);
    assert_eq!(queue.waiting(), 2);
    let mut opened_late = DiceQueue::default();
    opened_late.offer_first(&rolls, &|_| false, 0.0);
    assert_eq!(opened_late.waiting(), 0);
}

#[test]
fn each_queued_roll_s_reveal_is_known_ahead_and_gates_what_it_decides() {
    let mut queue = DiceQueue::default();
    queue.offer(
        &[
            roll(24, RollKind::Attack, &["vex"]),
            roll(25, RollKind::Damage, &["vex"]),
        ],
        1000.0,
    );
    let reveals = queue.reveals(1000.0);
    let attack = moment_times(DicePace::Full, 1000);
    let damage = moment_times(DicePace::Quick, 1000);
    assert_eq!(
        reveals,
        vec![
            (24, 1000.0 + f64::from(attack.reveal_ms)),
            (
                25,
                1000.0 + f64::from(attack.end_ms) + f64::from(damage.reveal_ms)
            ),
        ]
    );
    // The attack line waits for its own roll, a death after the damage for the damage roll.
    assert_eq!(outcome_at(&reveals, 24), Some(reveals[0].1));
    assert_eq!(outcome_at(&reveals, 26), Some(reveals[1].1));
    assert_eq!(
        outcome_at(&reveals, 23),
        None,
        "no roll decides an earlier event"
    );
    assert_eq!(last_reveal(&reveals), Some(reveals[1].1));
    // Once playing, the playing moment's reveal stays where it started.
    queue.advance(1500.0, &|_| None);
    assert_eq!(
        queue.reveals(1500.0)[0],
        (24, 1500.0 + f64::from(attack.reveal_ms))
    );
}

#[test]
fn a_battle_moved_back_drops_its_queue_and_replays_no_earlier_roll() {
    let mut queue = DiceQueue::default();
    let rolls: Vec<RollView> = (10..14)
        .map(|seq| roll(seq, RollKind::Attack, &["vex"]))
        .collect();
    queue.offer(&rolls, 0.0);
    queue.advance(0.0, &|_| None);
    assert!(queue.playing().is_some());
    let earlier = &rolls[..2];
    assert!(queue.is_behind(earlier), "a seek back reads fewer rolls");
    queue.restart(10.0);
    assert!(queue.playing().is_none());
    assert_eq!(queue.waiting(), 0);
    assert!(queue.reveals(10.0).is_empty());
    let skipped = queue
        .take_log()
        .into_iter()
        .filter(|entry| entry.part == "skipped")
        .count();
    assert_eq!(
        skipped, 4,
        "the playing moment and the three waiting are dropped"
    );
}

#[test]
fn a_spell_waits_for_the_roll_after_it_and_the_panels_tell_nothing_early() {
    let reveals = vec![(99, 2000.0), (100, 4000.0)];
    // The spell (98) is decided by its attack roll (99), not by anything after the next action.
    assert_eq!(decided_by(&reveals, 98, Some(101)), Some(2000.0));
    assert_eq!(decided_by(&reveals, 98, Some(99)), None);
    assert_eq!(decided_by(&reveals, 100, None), None);
    let line = |seq: u64, kind: &str| FeedLine {
        seq,
        kind: kind.to_owned(),
        text: format!("{kind} {seq}"),
        actor: None,
        target: None,
        path: Vec::new(),
        shots: Vec::new(),
        area: None,
        cue: None,
    };
    let mut before = combatant("ogre_1", Side::Enemies, "ogre");
    before.hit_points = 20;
    let mut after = before.clone();
    after.hit_points = 0;
    after.conditions = vec!["dead".to_owned()];
    let mut battle = battle(Vec::new(), None);
    battle.combatants = vec![after];
    battle.feed = vec![
        line(98, "spell_cast"),
        line(99, "attack_roll"),
        line(100, "damage"),
        line(102, "died"),
    ];
    let told = [before];
    // While the attack die rolls nothing of the hit or the death is told.
    let early = told_by(&battle, &told, &reveals, 1000.0);
    assert_eq!(
        early.feed.iter().map(|line| line.seq).collect::<Vec<_>>(),
        vec![98]
    );
    assert_eq!(early.combatants[0].hit_points, 20);
    assert!(early.combatants[0].conditions.is_empty());
    // The hit shows with its die; the death waits for the damage die.
    let hit = told_by(&battle, &told, &reveals, 2500.0);
    assert_eq!(
        hit.feed.iter().map(|line| line.seq).collect::<Vec<_>>(),
        vec![98, 99]
    );
    assert!(hit.combatants[0].conditions.is_empty());
    let all = told_by(&battle, &told, &reveals, 4000.0);
    assert_eq!(all.feed.len(), 4);
    assert_eq!(all.combatants[0].conditions, vec!["dead".to_owned()]);
}

#[test]
fn an_opening_initiative_throw_is_dropped_once_a_later_turn_is_under_way() {
    let mut queue = DiceQueue::default();
    queue.offer(
        &[
            roll(3, RollKind::Initiative, &["vex", "bram"]),
            roll(9, RollKind::Initiative, &["wolf"]),
        ],
        0.0,
    );
    queue.advance(0.0, &|_| None);
    // The turn that began at event 5 makes the opening's throw (3) stale, not a later one (9).
    queue.skip_before(RollKind::Initiative, 5, 100.0);
    assert!(queue.playing().is_none());
    assert_eq!(queue.waiting(), 1);
    assert_eq!(queue.reveals(100.0)[0].0, 9);
}

#[test]
fn the_openings_initiative_throw_survives_the_first_turn_starting_in_the_same_read() {
    // The rules roll initiative (3) and start turn 1 (4) in one tick: an opening still to play
    // holds the throw for its beat, so the first turn does not drop it.
    let throw = roll(3, RollKind::Initiative, &["vex", "bram", "wolf"]);
    let mut queue = DiceQueue::default();
    queue.hold_kind(RollKind::Initiative);
    queue.offer_first(
        std::slice::from_ref(&throw),
        &|roll| roll.kind == RollKind::Initiative,
        0.0,
    );
    queue.skip_before(RollKind::Initiative, 4, 0.0);
    assert_eq!(queue.waiting(), 1);
    assert!(
        !queue.take_log().iter().any(|entry| entry.part == "skipped"),
        "nothing skipped"
    );
    queue.release_kind(RollKind::Initiative, 2000.0);
    assert_eq!(queue.playing().map(|playing| playing.roll.seq), Some(3));
    // A page opened mid-battle has no opening to play: the throw has had its moment.
    let mut joined = DiceQueue::default();
    joined.offer_first(std::slice::from_ref(&throw), &|_| false, 0.0);
    joined.skip_before(RollKind::Initiative, 4, 0.0);
    assert_eq!(joined.waiting(), 0);
    assert!(joined.playing().is_none());
}

#[test]
fn a_restarted_battle_s_opening_throws_every_initiative_die_in_the_tray_through_the_first_turn() {
    let mut queue = DiceQueue::default();
    queue.offer(
        &[
            roll(40, RollKind::Attack, &["vex"]),
            roll(41, RollKind::Damage, &["vex"]),
        ],
        0.0,
    );
    queue.advance(0.0, &|_| None);
    // R: the new opening holds the throw (the intro takes the read first), and the restarted
    // battle's first read rolls initiative (3) and starts turn 1 (4) together.
    let rolls = [roll(3, RollKind::Initiative, &["vex", "bram", "wolf"])];
    assert!(queue.is_behind(&rolls));
    queue.hold_kind(RollKind::Initiative);
    queue.restart(10.0);
    queue.skip_stale_initiative(4, true, 10.0);
    queue.offer_first(&rolls, &|roll| roll.kind == RollKind::Initiative, 10.0);
    // Reads while the cards play.
    for at_ms in [500.0, 1000.0] {
        queue.skip_stale_initiative(4, true, at_ms);
        queue.offer(&rolls, at_ms);
        queue.advance(at_ms, &|_| None);
    }
    assert_eq!(queue.waiting(), 1);
    // The throw beat lets it go, and the next read comes 27 ms into the throw.
    queue.release_kind(RollKind::Initiative, 2000.0);
    queue.skip_stale_initiative(4, true, 2027.0);
    queue.offer(&rolls, 2027.0);
    let times = queue.playing().expect("thrown").times;
    queue.skip_stale_initiative(4, true, 2500.0);
    queue.advance(2000.0 + f64::from(times.reveal_ms), &|index| {
        Some([index as f32, 1.0])
    });
    let mut rollers: Vec<String> = queue
        .take_settled()
        .into_iter()
        .filter(|die| die.seq == 3)
        .filter_map(|die| die.roller)
        .collect();
    rollers.sort();
    assert_eq!(
        rollers,
        ["bram", "vex", "wolf"],
        "every die lands in the tray"
    );
    let log = queue.take_log();
    assert!(
        !log.iter()
            .any(|entry| entry.recipe == "dice.initiative" && entry.part == "skipped"),
        "{log:?}"
    );
    // Once the host lets the opening go, a throw that had its moment is passed over.
    let mut joined = DiceQueue::default();
    joined.offer_first(&rolls, &|_| true, 0.0);
    joined.skip_stale_initiative(4, false, 0.0);
    assert_eq!(joined.waiting(), 0);
}

#[test]
fn an_opening_skipped_before_its_throw_drops_the_throw() {
    let mut queue = DiceQueue::default();
    queue.hold_kind(RollKind::Initiative);
    queue.offer(&[roll(3, RollKind::Initiative, &["vex", "wolf"])], 0.0);
    queue.offer(&[roll(5, RollKind::Attack, &["vex"])], 0.0);
    queue.drop_kind(RollKind::Initiative, 100.0);
    assert_eq!(queue.playing().map(|playing| playing.roll.seq), Some(5));
    assert_eq!(queue.waiting(), 0);
    let log = queue.take_log();
    assert!(
        log.iter()
            .any(|entry| entry.recipe == "dice.initiative" && entry.part == "skipped"),
        "{log:?}"
    );
}

#[test]
fn a_feature_waits_for_the_attack_that_delivers_it_on_either_side_of_it() {
    let line = |seq: u64, kind: &str, actor: &str, feature: Option<&str>| FeedLine {
        seq,
        kind: kind.to_owned(),
        text: format!("{kind} {seq}"),
        actor: Some(actor.to_owned()),
        target: Some("berserker_1".to_owned()),
        path: Vec::new(),
        shots: Vec::new(),
        area: None,
        cue: Some(CueView {
            kind: CueKind::Target,
            spell: None,
            attack: None,
            damage_type: None,
            condition: None,
            from: None,
            to: None,
            thrown: false,
            heavy: false,
            feature: feature.map(str::to_owned),
        }),
    };
    // Told before its attack (Vex's Sneak Attack, then the shortbow), or after it.
    let before = [
        line(205, "turn_start", "hero-7", None),
        line(206, "sneak_attack", "hero-7", Some("sneak_attack")),
        line(207, "attack_roll", "hero-7", None),
        line(208, "damage", "hero-7", None),
    ];
    let lines: Vec<&FeedLine> = before.iter().collect();
    assert_eq!(delivering_attack(&lines, 1), Some(2));
    let after = [
        line(207, "attack_roll", "hero-7", None),
        line(208, "sneak_attack", "hero-7", Some("sneak_attack")),
    ];
    let lines: Vec<&FeedLine> = after.iter().collect();
    assert_eq!(delivering_attack(&lines, 1), Some(0));
    // Its look waits for that die (207), not the last one before it.
    let reveals = vec![(201, 1000.0), (207, 5000.0)];
    assert_eq!(outcome_at(&reveals, 206), Some(1000.0));
    assert_eq!(outcome_at(&reveals, 207), Some(5000.0));
    // No attack delivers a Rage, nor an attack in another turn; an attack is no feature.
    let rage = [
        line(300, "rage", "hero-9", Some("rage")),
        line(301, "turn_start", "hero-7", None),
        line(302, "attack_roll", "hero-9", None),
    ];
    let lines: Vec<&FeedLine> = rage.iter().collect();
    assert_eq!(delivering_attack(&lines, 0), None);
    assert_eq!(delivering_attack(&lines, 2), None);
}
