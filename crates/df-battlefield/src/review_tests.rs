use super::*;
use crate::turn_order_tests::{battle, combatant};
use crate::wire::{CoverView, ShotView, Side};

#[test]
fn feed_is_once_per_epoch_and_area_targets_survive() {
    let mut r = Review::new(42, true);
    let mut b = battle(
        vec![combatant("hero", Side::Heroes, "wizard")],
        Some("hero"),
    );
    r.state(None, &b, 0);
    let prior = b.clone();
    b.feed.push(FeedLine {
        seq: 1,
        kind: "spell_cast".into(),
        text: "do not log this".into(),
        actor: Some("hero".into()),
        target: None,
        path: vec![],
        shots: ["a", "b"]
            .map(|t| ShotView {
                target: t.into(),
                cover: CoverView::Half,
                hit: Some(t == "a"),
                critical: false,
            })
            .to_vec(),
        area: None,
        cue: None,
        motions: vec![],
    });
    r.state(Some(&prior), &b, 0);
    let count = r.pending.len();
    r.state(Some(&b), &b, 1);
    assert_eq!(count, r.pending.len());
    assert_eq!(
        r.pending
            .iter()
            .filter(|e| e.recipe.contains(":target:"))
            .count(),
        2
    );
    assert!(r.pending.iter().all(|e| !e.part.contains("do_not_log")));
    r.state(Some(&b), &prior, 1);
    r.state(Some(&prior), &b, 0);
    assert_eq!(r.epoch, 2);
    assert_eq!(
        r.pending
            .iter()
            .filter(|e| e.recipe.contains(":event:"))
            .count(),
        2
    );
}

#[test]
fn paused_play_clock_keeps_frame_spacing_and_stage_separate() {
    let mut r = Review::new(1, true);
    for page in [100., 140.] {
        r.clock(page, 33.);
        r.frame(Frame {
            seq: 77,
            stage: 21.,
            cpu: 8.,
            submit: page + 8.,
            late: 4.,
            skips: 0,
            fps: "30",
            bars: true,
            sound: "locked",
            take: "draw",
            key: "shot",
            eye: [0.; 3],
            aim: [0.; 3],
            mm: 45.,
            aperture: 2.,
            focus: 2.,
        });
    }
    assert_eq!(
        r.pending
            .iter()
            .filter(|entry| entry.recipe.contains(":lens:"))
            .count(),
        2
    );
    let f = r
        .pending
        .iter()
        .rev()
        .find(|e| e.recipe.contains(":frame:"))
        .unwrap();
    assert_eq!((f.at_ms, f.play_ms), (140., Some(33.)));
    assert!(f.part.contains("s:21.0/dt:40.0"));
    assert_eq!(
        r.pending
            .iter()
            .filter(|e| e.recipe.contains(":view:"))
            .count(),
        1
    );
    let cue = MotionCueView {
        id: 22,
        actor: "hero".into(),
        motion: None,
        weapon_class: None,
        clip: Some("draw".into()),
        variation: 0,
        looped: false,
        stop: false,
        delay_ms: 35,
        duration_ms: 500,
        release_ms: Some(280),
        target: None,
    };
    r.motion(77, &cue, 200.);
    assert!(
        r.pending
            .last()
            .unwrap()
            .part
            .contains("anchor:200.0/delay:35/marker:280")
    );
}

#[test]
fn long_records_respect_the_sink_and_overflow_is_detectable() {
    let mut r = Review::new(1, true);
    r.note(7, "path", "abc".repeat(84));
    assert_eq!(r.pending.len(), 3);
    assert!(r.pending.iter().all(|e| e.part.len() <= 96));
    assert_eq!(
        r.pending
            .iter()
            .map(|e| e.part.as_str())
            .collect::<String>(),
        "abc".repeat(84)
    );
    for _ in 0..16400 {
        r.note(7, "frame", "f".into());
    }
    assert_eq!(r.pending.len(), 16384);
    r.pending.clear();
    r.note(8, "frame", "f".into());
    assert_eq!(r.pending[0].recipe, "review:1:0:16404:frame:0");
}
