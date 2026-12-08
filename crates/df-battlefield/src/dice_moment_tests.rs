use crate::dice_moment::{DicePace, DiceQueue, moment_ms, moment_times, pace_of};
use crate::dice_roll::{RollKind, RollMode, RollView, RolledDie};
use crate::wire::VfxPhase;
use df_battle_dice::wire::{DiceThrowView, DieKind, DieTrackView};

fn track(frames: usize) -> DieTrackView {
    DieTrackView {
        kind: DieKind::D20,
        value: 14,
        labels: (1..=20).collect(),
        frames: vec![[0; 7]; frames],
    }
}

fn roll(seq: u64, kind: RollKind, rollers: &[&str]) -> RollView {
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
