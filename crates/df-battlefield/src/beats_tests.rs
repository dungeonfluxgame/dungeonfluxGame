use crate::beats::{BeatContext, NumberKind, beats};
use crate::feel::Kick;
use crate::vfx_play::{Landing, LandingKind};
use crate::wire::{CombatantView, CreatureSize, FeedLine, Side};

#[test]
fn damage_and_fall_keep_the_matte_through_roll_delay_and_slow_motion() {
    use crate::beats::{FALL_INSERT_MS, NUMBER_MS, ReactionMatte};
    let mut bars = ReactionMatte::default();
    bars.schedule(400., 650., NUMBER_MS);
    bars.schedule(1290., 650., FALL_INSERT_MS);
    assert!(!bars.active(390., 700.));
    assert!(bars.active(450., 770.));
    assert!(bars.active(1290., 1600.));
    assert!(bars.active(1951., 2400.));
    assert!(bars.active(2369., 2600.));
    assert!(!bars.active(2370., 2601.));
    bars.schedule(2450., 3000., NUMBER_MS);
    assert!(!bars.active(2500., 2999.));
    assert!(bars.active(2600., 3000.));
    assert!(!bars.active(4100., 4500.));
}

fn combatant(id: &str, hit_points: i64, conditions: &[&str]) -> CombatantView {
    CombatantView {
        id: id.to_owned(),
        name: id.to_owned(),
        side: Side::Enemies,
        kind: "goblin".to_owned(),
        size: CreatureSize::Small,
        col: 0,
        row: 0,
        hit_points,
        maximum: 10,
        temporary: 0,
        conditions: conditions.iter().map(|key| (*key).to_owned()).collect(),
        death_saves: None,
        visual: None,
    }
}

fn strike(target: &str, at_ms: f64, hit: Option<bool>, critical: bool) -> Landing {
    Landing {
        seq: 4,
        kind: LandingKind::Strike,
        target: Some(target.to_owned()),
        at_ms,
        hit,
        critical,
        family: 3,
        point: [1.0, 1.0, 1.0],
    }
}

fn context_beats(
    before: &[CombatantView],
    after: &[CombatantView],
    fresh: &[&FeedLine],
    landings: &[Landing],
) -> Vec<crate::beats::Beat> {
    let rumbles = |family: u32| family == 9;
    let chest_of = |_: &str| Some([0.0, 1.0, 0.0]);
    let moved = |_: &CombatantView, _: &CombatantView| Some([1.0, 0.0]);
    let context = BeatContext {
        now_ms: 1000.0,
        rumbles: &rumbles,
        chest_of: &chest_of,
        moved: &moved,
        rolls: &[],
    };
    beats(before, after, fresh, landings, &context)
}

#[test]
fn damage_stays_over_the_same_shoulder_during_a_dolly() {
    let size = [96., 40.];
    let view = (1280., 720.);
    let offset = Some((174., 0.));
    for x in [659., 643., 639., 610.] {
        let [l, t, _, _] =
            crate::beats::follow_number([x, 240.], size, view, false, &[], offset).unwrap();
        assert_eq!([l, t], [x + 126., 220.]);
    }
    let rail = [[960., 0., 320., 720.]];
    let [l, _, w, _] =
        crate::beats::follow_number([790., 210.], size, view, false, &rail, offset).unwrap();
    assert!(l + w <= 960.);
}

#[test]
fn close_hit_can_clear_a_large_defenders_chest() {
    let [x, _, w, _] = crate::beats::number_slot(
        [550., 320.],
        [110., 42.],
        (1280., 720.),
        false,
        &[[410., 130., 280., 350.]],
    )
    .unwrap();
    assert!(x + w <= 410. || x >= 690.);
}

#[test]
fn blast_includes_the_far_corner_of_a_large_defender() {
    let mut actor = combatant("giant", 70, &[]);
    actor.size = CreatureSize::Large;
    actor.col = 5;
    actor.row = 9;
    let mut area = crate::wire::AreaView {
        shape: "sphere".into(),
        origin: [7, 11],
        origin_h_m: 0.,
        size_ft: 5,
        squares: vec![[6, 10]],
        damage_type: Some("fire".into()),
    };
    assert!(area.intersects(&actor));
    area.squares = vec![[7, 10], [4, 9], [5, 8]];
    assert!(!area.intersects(&actor));
}

#[test]
fn clustered_numbers_never_overlap_in_the_tower_blast() {
    let mut reserved = vec![[885., 0., 395., 720.], [40., 490., 360., 205.]];
    for (x, y) in [
        (450., 270.),
        (460., 292.),
        (500., 355.),
        (500., 356.),
        (575., 402.),
        (622., 332.),
        (688., 355.),
        (712., 392.),
        (708., 414.),
    ] {
        let rect =
            crate::beats::number_slot([x, y], [82., 49.], (1280., 720.), true, &reserved).unwrap();
        let [l, t, w, h] = rect;
        assert!(
            reserved
                .iter()
                .all(|&[a, b, c, d]| l + w <= a || l >= a + c || t + h <= b || t >= b + d)
        );
        reserved.push(rect);
    }
}

#[test]
fn a_hit_shakes_and_shows_its_damage_when_the_blow_lands() {
    let before = [combatant("goblin", 10, &[])];
    let after = [combatant("goblin", 4, &[])];
    let out = context_beats(
        &before,
        &after,
        &[],
        &[strike("goblin", 1800.0, Some(true), true)],
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].at_ms, 1800.0, "timed by the blow, not the read");
    assert_eq!(
        out[0].kick,
        Some(Kick::Hit {
            share: 0.6,
            critical: true,
            rumble: false
        })
    );
    let number = out[0].number.as_ref().expect("a number");
    assert_eq!(number.kind, NumberKind::Damage(6));
    assert!(number.critical);
    assert_eq!(number.family, Some(3));
}

#[test]
fn a_blast_keeps_the_fall_in_its_wide_shot_and_preserves_an_unrelated_insert() {
    use crate::wire::{AreaView, CoverView, ShotView};
    let line = FeedLine {
        seq: 4,
        kind: "spell_cast".into(),
        text: String::new(),
        actor: Some("mage".into()),
        target: None,
        path: vec![],
        cue: None,
        motions: vec![],
        area: Some(AreaView {
            shape: "sphere".into(),
            origin: [1, 2],
            origin_h_m: 0.,
            size_ft: 20,
            squares: vec![[1, 2], [1, 3]],
            damage_type: Some("fire".into()),
        }),
        shots: ["a", "b"]
            .map(|id| ShotView {
                target: id.into(),
                cover: CoverView::None,
                hit: None,
                critical: false,
            })
            .to_vec(),
    };
    let before = ["a", "b", "c"].map(|id| combatant(id, 10, &[]));
    let after = ["a", "b", "c"].map(|id| combatant(id, 0, &["dead"]));
    let out = context_beats(&before, &after, &[&line], &[]);
    let recipients = out
        .iter()
        .filter_map(|b| b.number.as_ref()?.recipient.as_deref())
        .collect::<Vec<_>>();
    assert_eq!(recipients, ["a", "b"]);
    assert_eq!(
        out.iter()
            .filter(|b| matches!(b.kick, Some(Kick::Hit { .. })))
            .count(),
        2,
        "one shared hit and the separate strike"
    );
    let inserts = out
        .iter()
        .filter_map(|b| match &b.kick {
            Some(Kick::Death { id }) => Some(id.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(inserts, ["c"]);
    assert_eq!(out.iter().filter(|b| b.number.is_some()).count(), 3);
    let pair = context_beats(&before[..2], &after[..2], &[&line], &[]);
    assert!(
        !pair
            .iter()
            .any(|b| matches!(b.kick, Some(Kick::Death { .. })))
    );

    let one = [after[0].clone(), combatant("b", 3, &[])];
    let hits = [
        strike("a", 1700., Some(true), false),
        strike("b", 1700., Some(true), false),
    ];
    let blast = context_beats(&before[..2], &one, &[&line], &hits);
    let mut inserts = blast
        .iter()
        .filter(|b| matches!(&b.kick, Some(Kick::Death { id }) if id == "a"));
    assert_eq!(inserts.next().unwrap().at_ms, 1970.);
    assert!(inserts.next().is_none());
    let results = blast
        .iter()
        .filter(|b| b.number.is_some())
        .map(|b| b.at_ms)
        .collect::<Vec<_>>();
    assert_eq!(results, [1700., 1700.]);
}

#[test]
fn a_miss_says_so_a_heal_breathes_and_a_fall_gets_its_beat() {
    let before = [
        combatant("a", 10, &[]),
        combatant("b", 3, &[]),
        combatant("c", 5, &[]),
    ];
    let after = [
        combatant("a", 10, &[]),
        combatant("b", 8, &[]),
        combatant("c", 0, &["dead"]),
    ];
    let landings = [
        strike("a", 1500.0, Some(false), false),
        strike("c", 1700.0, Some(true), false),
    ];
    let out = context_beats(&before, &after, &[], &landings);
    let miss = out
        .iter()
        .find(|beat| beat.kick == Some(Kick::Miss))
        .expect("a miss");
    assert_eq!(
        miss.number.as_ref().map(|number| number.kind),
        Some(NumberKind::Miss)
    );
    let heal = out
        .iter()
        .find(|beat| beat.kick == Some(Kick::Heal))
        .expect("a heal");
    assert_eq!(
        heal.number.as_ref().map(|number| number.kind),
        Some(NumberKind::Heal(5))
    );
    let fall = out
        .iter()
        .find(|beat| matches!(beat.kick, Some(Kick::Death { .. })))
        .expect("a fall");
    assert!(fall.at_ms > 1700.0, "the fall follows its blow");
}

#[test]
fn a_lethal_hit_reports_the_result_without_a_second_damage_total() {
    for (conditions, result) in [
        (&["dead"][..], NumberKind::Defeated),
        (&["unconscious"][..], NumberKind::Down),
    ] {
        let out = context_beats(
            &[combatant("a", 6, &[])],
            &[combatant("a", 0, conditions)],
            &[],
            &[strike("a", 1200., Some(true), false)],
        );
        let number = out.iter().find_map(|b| b.number.as_ref()).unwrap();
        assert_eq!(number.kind, result);
    }
}

#[test]
fn a_miss_with_mastery_damage_shows_one_graze_at_contact() {
    let before = [combatant("a", 10, &[])];
    let after = [combatant("a", 7, &[])];
    let lines = [(4, "attack_roll"), (5, "mastery"), (6, "damage")].map(|(seq, k)| FeedLine {
        seq,
        kind: k.into(),
        text: String::new(),
        actor: Some("hero".into()),
        target: Some("a".into()),
        path: Vec::new(),
        shots: Vec::new(),
        area: None,
        cue: None,
        motions: Vec::new(),
    });
    let fresh = lines.iter().collect::<Vec<_>>();
    let out = context_beats(
        &before,
        &after,
        &fresh,
        &[strike("a", 1500., Some(false), false)],
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].at_ms, 1500.);
    assert_eq!(out[0].number.as_ref().unwrap().kind, NumberKind::Graze(3));
}

#[test]
fn a_push_nudges_the_camera_the_way_its_creature_went() {
    let before = [combatant("a", 10, &[])];
    let after = [combatant("a", 10, &[])];
    let line = FeedLine {
        seq: 5,
        kind: "pushed".to_owned(),
        text: "pushed".to_owned(),
        actor: Some("a".to_owned()),
        target: None,
        path: Vec::new(),
        shots: Vec::new(),
        area: None,
        cue: None,
        motions: Vec::new(),
    };
    let out = context_beats(&before, &after, &[&line], &[]);
    assert_eq!(
        out[0].kick,
        Some(Kick::Shove {
            direction: [1.0, 0.0]
        })
    );
}

#[test]
fn multi_strike_batch_emits_individual_damage_numbers_from_rolls() {
    use crate::dice_roll::{HealthChange, RollKind, RollMode, RollView};
    let before = [combatant("sable", 72, &[])];
    let after = [combatant("sable", 38, &[])];
    let lines = [(10, "damage"), (12, "damage")].map(|(seq, kind)| FeedLine {
        seq,
        kind: kind.into(),
        text: String::new(),
        actor: Some("kuro".into()),
        target: Some("sable".into()),
        path: Vec::new(),
        shots: Vec::new(),
        area: None,
        cue: None,
        motions: Vec::new(),
    });
    let fresh: Vec<&FeedLine> = lines.iter().collect();
    let rolls = [
        RollView {
            seq: 10,
            kind: RollKind::Damage,
            area_cast: None,
            roller: Some("kuro".into()),
            target: Some("sable".into()),
            headline: "Kuro deals 18".into(),
            detail: None,
            need: None,
            mode: RollMode::Normal,
            dice: Vec::new(),
            chips: Vec::new(),
            total: 18,
            natural: None,
            outcome: None,
            margin: None,
            health: Some(HealthChange {
                name: "Sable".into(),
                before: 72,
                after: 54,
                maximum: 80,
            }),
            throw: None,
            settle_ms: 0,
            moment_ms: 0,
        },
        RollView {
            seq: 12,
            kind: RollKind::Damage,
            area_cast: None,
            roller: Some("kuro".into()),
            target: Some("sable".into()),
            headline: "Kuro deals 16".into(),
            detail: None,
            need: None,
            mode: RollMode::Normal,
            dice: Vec::new(),
            chips: Vec::new(),
            total: 16,
            natural: None,
            outcome: None,
            margin: None,
            health: Some(HealthChange {
                name: "Sable".into(),
                before: 54,
                after: 38,
                maximum: 80,
            }),
            throw: None,
            settle_ms: 0,
            moment_ms: 0,
        },
    ];
    let rumbles = |_: u32| false;
    let chest_of = |_: &str| Some([0.0, 1.0, 0.0]);
    let moved = |_: &CombatantView, _: &CombatantView| None;
    let context = BeatContext {
        now_ms: 1000.0,
        rumbles: &rumbles,
        chest_of: &chest_of,
        moved: &moved,
        rolls: &rolls,
    };
    let landings = [
        strike("sable", 1500.0, Some(true), true),
        strike("sable", 2500.0, Some(true), false),
    ];
    let out = beats(&before, &after, &fresh, &landings, &context);
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].at_ms, 1500.0);
    assert_eq!(out[0].roll_seq, Some(10));
    assert_eq!(out[0].number.as_ref().unwrap().kind, NumberKind::Damage(18));
    assert!(out[0].number.as_ref().unwrap().critical);
    assert_eq!(out[1].at_ms, 2500.0);
    assert_eq!(out[1].roll_seq, Some(12));
    assert_eq!(out[1].number.as_ref().unwrap().kind, NumberKind::Damage(16));
    assert!(!out[1].number.as_ref().unwrap().critical);
    let reveals = [(10_u64, 1520.0), (12_u64, 2540.0)];
    assert_eq!(
        crate::dice_moment::outcome_at(&reveals, out[0].roll_seq.unwrap()),
        Some(1520.0)
    );
    assert_eq!(
        crate::dice_moment::outcome_at(&reveals, out[1].roll_seq.unwrap()),
        Some(2540.0)
    );
}

#[test]
fn single_strike_waits_for_damage_reveal_not_attack_reveal() {
    use crate::dice_roll::{HealthChange, RollKind, RollMode, RollView};
    let before = [combatant("sable", 80, &[])];
    let after = [combatant("sable", 72, &[])];
    let lines = [(4, "attack_roll"), (5, "damage")].map(|(seq, kind)| FeedLine {
        seq,
        kind: kind.into(),
        text: String::new(),
        actor: Some("kuro".into()),
        target: Some("sable".into()),
        path: Vec::new(),
        shots: Vec::new(),
        area: None,
        cue: None,
        motions: Vec::new(),
    });
    let fresh: Vec<&FeedLine> = lines.iter().collect();
    let rolls = [RollView {
        seq: 5,
        kind: RollKind::Damage,
        area_cast: None,
        roller: Some("kuro".into()),
        target: Some("sable".into()),
        headline: "Kuro deals 8".into(),
        detail: None,
        need: None,
        mode: RollMode::Normal,
        dice: Vec::new(),
        chips: Vec::new(),
        total: 8,
        natural: None,
        outcome: None,
        margin: None,
        health: Some(HealthChange {
            name: "Sable".into(),
            before: 80,
            after: 72,
            maximum: 80,
        }),
        throw: None,
        settle_ms: 0,
        moment_ms: 0,
    }];
    let rumbles = |_: u32| false;
    let chest_of = |_: &str| Some([0.0, 1.0, 0.0]);
    let moved = |_: &CombatantView, _: &CombatantView| None;
    let context = BeatContext {
        now_ms: 1000.0,
        rumbles: &rumbles,
        chest_of: &chest_of,
        moved: &moved,
        rolls: &rolls,
    };
    let out = beats(
        &before,
        &after,
        &fresh,
        &[strike("sable", 1500.0, Some(true), false)],
        &context,
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].roll_seq, Some(5));
    let reveals = [(4_u64, 1000.0), (5_u64, 2200.0)];
    assert_eq!(
        crate::dice_moment::outcome_at(&reveals, out[0].roll_seq.unwrap()),
        Some(2200.0)
    );
}
