use std::path::PathBuf;

use crate::gallery::{Gallery, STEP_MS, Section, entries};
use crate::vfx::{Form, VfxManifest};
use crate::wire::{CueKind, CueView};

fn manifest() -> VfxManifest {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/vfx/manifest.json");
    let text = std::fs::read_to_string(path).expect("the effect manifest");
    serde_json::from_str(&text).expect("the effect manifest reads")
}

#[test]
fn the_gallery_holds_every_spell_attack_and_feature_as_the_cue_it_makes_most() {
    let manifest = manifest();
    let all = entries(&manifest);
    assert_eq!(
        all.len(),
        manifest.spells.len() + manifest.attacks.len() + manifest.features.len()
    );
    let fireball = all
        .iter()
        .find(|entry| entry.section == Section::Spell && entry.id == "fireball")
        .expect("fireball");
    assert_eq!(fireball.kind, CueKind::Area);
    assert_eq!(fireball.family, "fire");
    let longbow = all
        .iter()
        .find(|entry| entry.id == "longbow")
        .expect("longbow");
    assert_eq!(longbow.kind, CueKind::Ranged);
    let line = longbow.line(7, ("hero-1", [2, 2]), ("foe-1", [8, 3]), (12, 10));
    assert_eq!(line.shots.len(), 1);
    assert_eq!(
        line.cue.as_ref().and_then(|cue| cue.attack.as_deref()),
        Some("longbow")
    );
    let burst = fireball.line(8, ("hero-1", [2, 2]), ("foe-1", [0, 9]), (12, 10));
    let area = burst.area.expect("an area round the target");
    assert!(
        area.squares.contains(&[0, 9])
            && area.squares.iter().all(|[col, row]| *col < 12 && *row < 10)
    );
    // Every entry is played as one of its own forms, so the caption names what the library made.
    for entry in &all {
        assert_eq!(
            manifest.look(&entry.cue(), Some("sphere")).form,
            entry.form,
            "{}",
            entry.id
        );
    }
}

#[test]
fn the_gallery_steps_on_a_timer_and_by_key_and_keeps_to_a_family() {
    let mut gallery = Gallery::new(entries(&manifest()));
    let (first, at, count) = gallery.due(0.0).expect("the first plays at once");
    assert_eq!(at, 1);
    assert!(gallery.due(STEP_MS - 1.0).is_none());
    let (second, at, _) = gallery.due(STEP_MS).expect("the next on the timer");
    assert_eq!(at, 2);
    assert_ne!(first, second);
    gallery.step(-1);
    let (again, _, _) = gallery.due(STEP_MS + 1.0).expect("a key plays at once");
    assert_eq!(again, first);
    gallery.step(-1);
    let (last, at, _) = gallery.due(STEP_MS + 2.0).expect("back past the first");
    assert_eq!(at, count, "{last:?}");
    gallery.next_family();
    let family = gallery.family().expect("a family").to_owned();
    for step in 0..5 {
        let (entry, _, _) = gallery
            .due(f64::from(step) * STEP_MS * 2.0 + 10.0 * STEP_MS)
            .expect("due");
        assert_eq!(entry.family, family);
    }
}

#[test]
fn a_feature_s_strike_rides_a_ranged_attack_as_a_bolt_and_a_melee_one_as_its_swing() {
    let manifest = manifest();
    let cue = CueView {
        kind: CueKind::Target,
        spell: None,
        attack: None,
        damage_type: None,
        condition: None,
        from: None,
        to: None,
        thrown: false,
        heavy: false,
        feature: Some("sneak_attack".to_owned()),
    };
    let look = manifest.look(&cue, None);
    assert_eq!(look.form, Form::Thrust);
    let shot = manifest.delivered(look.clone(), CueKind::Ranged);
    assert_eq!(
        (shot.form, shot.recipe.as_str(), shot.family.as_str()),
        (Form::Bolt, "feature:sneak_attack/bolt/shadow", "shadow")
    );
    assert_eq!(manifest.delivered(look.clone(), CueKind::Melee), look);
    // A feature that is no strike (a rise) stays as it is either way.
    let rise = manifest.look(
        &CueView {
            feature: Some("bardic_inspiration".to_owned()),
            ..cue
        },
        None,
    );
    assert_eq!(manifest.delivered(rise.clone(), CueKind::Ranged), rise);
}
