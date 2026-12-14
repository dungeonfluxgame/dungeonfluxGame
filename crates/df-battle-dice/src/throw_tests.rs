use crate::playback::pose_at;
use crate::solids::Solid;
use crate::throw::{
    DieRoll, MAXIMUM_DICE, MAXIMUM_TRACK_FRAMES, MINIMUM_FLATNESS, ThrowError, dice_for, relabelled,
};
use crate::wire::{DiceThrowView, DieKind, DieTrackView, TRACK_FRAME_MS};
use crate::{FakeTumbler, RapierTumbler, throw_dice};

fn values_of(kind: DieKind) -> std::ops::RangeInclusive<u8> {
    let lowest = Solid::of(kind).lowest_label();
    lowest..=lowest + kind.sides() as u8 - 1
}

/// The number die `track` reads at rest, from its last frame and its labels.
fn reading(track: &DieTrackView) -> u8 {
    let solid = Solid::of(track.kind);
    let rest = pose_at(track, f32::MAX).unwrap();
    track.labels[solid.reading_index(rest.rotation)]
}

fn assert_reads(view: &DiceThrowView, dice: &[DieRoll], context: &str) {
    assert_eq!(view.dice.len(), dice.len());
    for (track, die) in view.dice.iter().zip(dice) {
        assert_eq!(track.kind, die.kind);
        assert_eq!(track.value, die.value);
        assert_eq!(reading(track), die.value, "{context}: {:?}", die.kind);
        assert!(
            track.frames.len() <= MAXIMUM_TRACK_FRAMES,
            "{context}: unbounded"
        );
        let solid = Solid::of(track.kind);
        let mut labels = track.labels.clone();
        labels.sort_unstable();
        let mut printed = solid.labels.clone();
        printed.sort_unstable();
        assert_eq!(labels, printed, "{context}: numbers lost");
        for (face, across) in solid.opposite.iter().enumerate() {
            assert_eq!(
                track.labels[face] + track.labels[*across],
                solid.opposite_sum()
            );
        }
    }
}

#[test]
fn relabelling_puts_any_value_on_any_reading_face() {
    for kind in DieKind::ALL {
        let solid = Solid::of(kind);
        for seed in 0..40_u64 {
            let rotation = crate::throw::launches(seed, &[DieRoll { kind, value: 1 }])[0].rotation;
            for value in values_of(kind) {
                let labels = relabelled(&solid, rotation, value);
                assert_eq!(
                    labels[solid.reading_index(rotation)],
                    value,
                    "{kind:?} {value}"
                );
                for (face, across) in solid.opposite.iter().enumerate() {
                    assert_eq!(labels[face] + labels[*across], solid.opposite_sum());
                }
            }
        }
    }
}

#[test]
fn rapier_dice_settle_flat_on_the_servers_value_for_every_kind_and_many_seeds() {
    let tumbler = RapierTumbler::new();
    for kind in DieKind::ALL {
        for (seed, value) in (0..24_u64).zip(values_of(kind).cycle()) {
            let dice = [DieRoll { kind, value }];
            let view = throw_dice(&tumbler, seed * 7919 + 3, &dice).unwrap();
            assert_reads(&view, &dice, &format!("seed {seed}"));
            let track = &view.dice[0];
            assert!(
                track.frames.len() < MAXIMUM_TRACK_FRAMES,
                "{kind:?} seed {seed} never rested"
            );
            let rest = pose_at(track, f32::MAX).unwrap();
            let flatness = Solid::of(kind).flatness(rest.rotation);
            assert!(
                flatness > MINIMUM_FLATNESS,
                "{kind:?} seed {seed} cocked: {flatness}"
            );
            let height_mm = track.frames.last().unwrap()[1];
            assert!(
                (0..400).contains(&height_mm),
                "{kind:?} seed {seed} left the tray"
            );
        }
    }
}

#[test]
fn several_dice_tumble_together_and_each_reads_its_value() {
    let tumbler = RapierTumbler::new();
    let advantage = [
        DieRoll {
            kind: DieKind::D20,
            value: 20,
        },
        DieRoll {
            kind: DieKind::D20,
            value: 1,
        },
    ];
    for seed in 0..10 {
        assert_reads(
            &throw_dice(&tumbler, seed, &advantage).unwrap(),
            &advantage,
            "advantage",
        );
    }
    let handful: Vec<DieRoll> = (0..MAXIMUM_DICE)
        .map(|index| DieRoll {
            kind: DieKind::D6,
            value: (index % 6) as u8 + 1,
        })
        .collect();
    let view = throw_dice(&tumbler, 99, &handful).unwrap();
    assert_reads(&view, &handful, "twelve d6");
    let percentile = dice_for(100, 100).unwrap();
    assert_reads(
        &throw_dice(&tumbler, 5, &percentile).unwrap(),
        &percentile,
        "d100",
    );
}

#[test]
fn the_same_seed_throws_the_same_tumble() {
    let tumbler = RapierTumbler::new();
    let dice = [
        DieRoll {
            kind: DieKind::D20,
            value: 13,
        },
        DieRoll {
            kind: DieKind::D8,
            value: 4,
        },
    ];
    let first = throw_dice(&tumbler, 4242, &dice).unwrap();
    let again = throw_dice(&tumbler, 4242, &dice).unwrap();
    assert_eq!(first, again);
    let other = throw_dice(&tumbler, 4243, &dice).unwrap();
    assert_ne!(first.dice[0].frames, other.dice[0].frames);
}

#[test]
fn a_throw_rests_in_human_time() {
    let tumbler = RapierTumbler::new();
    let mut settles: Vec<u32> = (0..30)
        .map(|seed| {
            throw_dice(
                &tumbler,
                seed,
                &[DieRoll {
                    kind: DieKind::D20,
                    value: 11,
                }],
            )
            .unwrap()
            .settle_ms
        })
        .collect();
    settles.sort_unstable();
    let median = settles[settles.len() / 2];
    assert!(
        (600..=3000).contains(&median),
        "median settle {median} ms: {settles:?}"
    );
    assert!(
        settles
            .iter()
            .all(|settle| *settle as f32 >= TRACK_FRAME_MS)
    );
}

#[test]
fn the_fake_throws_the_same_shape_of_track() {
    let dice = [
        DieRoll {
            kind: DieKind::D12,
            value: 7,
        },
        DieRoll {
            kind: DieKind::D4,
            value: 2,
        },
    ];
    let view = throw_dice(&FakeTumbler, 1, &dice).unwrap();
    assert_reads(&view, &dice, "fake");
    assert_eq!(view, throw_dice(&FakeTumbler, 1, &dice).unwrap());
}

#[test]
fn a_throw_refuses_numbers_a_die_lacks_and_too_many_dice() {
    let d6 = |value| DieRoll {
        kind: DieKind::D6,
        value,
    };
    assert_eq!(
        throw_dice(&FakeTumbler, 0, &[d6(7)]),
        Err(ThrowError::InvalidValue {
            kind: DieKind::D6,
            value: 7
        })
    );
    assert_eq!(
        throw_dice(&FakeTumbler, 0, &[]),
        Err(ThrowError::InvalidCount(0))
    );
    assert_eq!(
        throw_dice(&FakeTumbler, 0, &[d6(1); MAXIMUM_DICE + 1]),
        Err(ThrowError::InvalidCount(MAXIMUM_DICE + 1))
    );
}

#[test]
fn rolled_numbers_map_to_physical_dice() {
    assert_eq!(
        dice_for(20, 17),
        Some(vec![DieRoll {
            kind: DieKind::D20,
            value: 17
        }])
    );
    assert_eq!(dice_for(3, 2), None);
    assert_eq!(dice_for(6, 0), None);
    let percent = |value| dice_for(100, value).unwrap();
    assert_eq!(percent(100)[0].value, 0);
    assert_eq!(percent(100)[1].value, 10);
    assert_eq!(percent(37)[0].value, 3);
    assert_eq!(percent(37)[1].value, 7);
    assert_eq!(percent(40)[1].value, 10);
    assert_eq!(percent(5)[0].value, 0);
}

#[test]
fn a_seeded_throw_carries_no_tracks_and_the_page_tumbles_it_to_the_servers_values() {
    let dice = [
        DieRoll {
            kind: DieKind::D20,
            value: 17,
        },
        DieRoll {
            kind: DieKind::Percentile,
            value: 4,
        },
        DieRoll {
            kind: DieKind::D10,
            value: 10,
        },
    ];
    let seeded = DiceThrowView::seeded(77, &dice).unwrap();
    assert!(seeded.needs_tumble());
    assert_eq!(seeded.seed, Some(77));
    assert_eq!(
        seeded.settle_ms,
        crate::SEEDED_SETTLE_MS + 2 * crate::SEEDED_SETTLE_MS_PER_DIE
    );
    assert!(
        seeded
            .dice
            .iter()
            .all(|die| die.frames.is_empty() && die.labels.is_empty())
    );
    let tumbler = RapierTumbler::new();
    let tumbled = seeded.materialize_with(&tumbler).unwrap();
    assert!(!tumbled.needs_tumble());
    assert_reads(&tumbled, &dice, "seeded");
    assert_eq!(tumbled.settle_ms, seeded.settle_ms);
    let longest_ms = tumbled
        .dice
        .iter()
        .map(DieTrackView::settle_ms)
        .fold(0.0, f32::max);
    assert!(
        (longest_ms - seeded.settle_ms as f32).abs() <= TRACK_FRAME_MS,
        "fitted to the server's pace: {longest_ms} ms"
    );
    assert_eq!(tumbled, seeded.materialize_with(&tumbler).unwrap());
    assert_eq!(tumbled, tumbled.materialize_with(&tumbler).unwrap());
}

#[test]
fn a_seeded_throw_is_a_fraction_of_a_tracked_one_on_the_wire_and_reads_old_throws() {
    let dice = [
        DieRoll {
            kind: DieKind::D20,
            value: 20,
        },
        DieRoll {
            kind: DieKind::D20,
            value: 3,
        },
    ];
    let seeded = DiceThrowView::seeded(4242, &dice).unwrap();
    let tracked = throw_dice(&RapierTumbler::new(), 4242, &dice).unwrap();
    let seeded_json = serde_json::to_string(&seeded).unwrap();
    let tracked_json = serde_json::to_string(&tracked).unwrap();
    assert!(
        seeded_json.len() * 20 < tracked_json.len(),
        "seeded {} bytes, tracked {} bytes",
        seeded_json.len(),
        tracked_json.len()
    );
    assert_eq!(
        serde_json::from_str::<DiceThrowView>(&seeded_json).unwrap(),
        seeded
    );
    let old = r#"{"dice":[{"kind":"d6","value":3,"labels":[1,2,3,4,5,6],
        "frames":[[0,330,0,0,0,0,32767]]}],"settle_ms":0}"#;
    let old: DiceThrowView = serde_json::from_str(old).unwrap();
    assert_eq!(old.seed, None);
    assert!(!old.needs_tumble());
}

#[test]
fn a_seeded_throw_refuses_what_a_tracked_one_refuses() {
    let d6 = |value| DieRoll {
        kind: DieKind::D6,
        value,
    };
    assert_eq!(
        DiceThrowView::seeded(0, &[d6(7)]),
        Err(ThrowError::InvalidValue {
            kind: DieKind::D6,
            value: 7
        })
    );
    assert_eq!(
        DiceThrowView::seeded(0, &[]),
        Err(ThrowError::InvalidCount(0))
    );
}
