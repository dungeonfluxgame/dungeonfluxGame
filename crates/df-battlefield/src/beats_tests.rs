use crate::beats::{BeatContext, NumberKind, beats};
use crate::feel::Kick;
use crate::vfx_play::{Landing, LandingKind};
use crate::wire::{CombatantView, CreatureSize, FeedLine, Side};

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
    };
    beats(before, after, fresh, landings, &context)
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
    };
    let out = context_beats(&before, &after, &[&line], &[]);
    assert_eq!(
        out[0].kick,
        Some(Kick::Shove {
            direction: [1.0, 0.0]
        })
    );
}
