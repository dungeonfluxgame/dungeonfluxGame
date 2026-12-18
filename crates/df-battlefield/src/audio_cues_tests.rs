use std::path::PathBuf;

use crate::audio::{AudioManifest, AudioManifestError, Bus};
use crate::audio_cues::{
    AFTER_BLOW_MS, AMBIENCE_GAP_MS, AmbienceClock, Anchor, BODY_FALL_CONTACT_MS, CueDirector,
    DropReason, Play, Shuffle, Variants, VoiceLimit, most_voices,
};
use crate::dice_moment::DiceCue;
use crate::motion::STEP_MS;
use crate::vfx::{Form, VfxManifest};
use crate::vfx_play::{Landing, LandingKind};
use crate::wire::{
    CombatantView, CoverView, CreatureSize, CueKind, CueView, FeedLine, ShotView, Side,
    VfxLogEntry, VfxPhase,
};

fn assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle")
}

fn sounds() -> AudioManifest {
    let text = std::fs::read_to_string(assets().join("audio/manifest.json")).expect("manifest");
    serde_json::from_str(&text).expect("the sound manifest parses")
}

fn director() -> CueDirector {
    let text = std::fs::read_to_string(assets().join("vfx/manifest.json")).expect("vfx manifest");
    let effects: VfxManifest = serde_json::from_str(&text).expect("the vfx manifest parses");
    let mut director = CueDirector::new(sounds(), effects, 7);
    director.set_ambience(Some("church"));
    director
}

#[test]
fn every_effect_family_and_damage_type_has_its_own_sounds() {
    let text = std::fs::read_to_string(assets().join("vfx/manifest.json")).expect("vfx manifest");
    let effects: VfxManifest = serde_json::from_str(&text).expect("the vfx manifest parses");
    let sounds = sounds();
    sounds.validate().expect("the sound manifest is valid");
    for family in effects.families.keys() {
        assert!(
            sounds.families.contains_key(family),
            "effect family {family} has no sounds"
        );
    }
    for damage_type in effects.damage_families.keys() {
        assert!(
            sounds.damage_families.contains_key(damage_type),
            "damage type {damage_type} has no sound family"
        );
    }
}

#[test]
fn every_weapon_and_stat_block_attack_has_its_own_class_or_sounds_its_family() {
    let text = std::fs::read_to_string(assets().join("vfx/manifest.json")).expect("vfx manifest");
    let effects: VfxManifest = serde_json::from_str(&text).expect("the vfx manifest parses");
    let sounds = sounds();
    // An attack of a weapon family, or of none (its damage type decides), sounds a weapon's
    // class; an attack of another family deliberately sounds that family's impact.
    let weapon = |family: &Option<String>| {
        family
            .as_ref()
            .is_none_or(|family| sounds.families[sounds.sound_family(family, None)].weapon)
    };
    for (id, attack) in &effects.attacks {
        if attack.forms.contains_key("melee") && weapon(&attack.family) {
            assert!(
                sounds.melee.contains_key(id),
                "melee attack {id} has no class"
            );
        }
        let missile = attack.forms.get("ranged") == Some(&Form::Missile);
        let weapon_shot = attack.forms.contains_key("ranged")
            && attack.family.is_some()
            && weapon(&attack.family);
        if missile || weapon_shot {
            assert!(
                sounds.ranged.contains_key(id),
                "ranged attack {id} has no class"
            );
        }
    }
    for id in sounds.melee.keys().chain(sounds.ranged.keys()) {
        assert!(
            effects.attacks.contains_key(id),
            "{id} names no attack the effects know"
        );
    }
}

#[test]
fn an_unknown_family_sounds_its_damage_types_family_else_a_plain_hit() {
    let sounds = sounds();
    assert_eq!(sounds.sound_family("fire", Some("cold")), "fire");
    assert_eq!(sounds.sound_family("renamed", Some("cold")), "frost");
    assert_eq!(
        sounds.sound_family("renamed", None),
        sounds.family_default.as_str()
    );
    assert!(sounds.families.contains_key(&sounds.family_default));
}

fn combatant(id: &str, kind: &str, side: Side) -> CombatantView {
    CombatantView {
        id: id.to_owned(),
        name: id.to_owned(),
        side,
        kind: kind.to_owned(),
        size: CreatureSize::Medium,
        col: 0,
        row: 0,
        hit_points: 10,
        maximum: 10,
        temporary: 0,
        conditions: Vec::new(),
        death_saves: None,
        visual: None,
    }
}

fn party() -> Vec<CombatantView> {
    vec![
        combatant("hero-1", "fighter_melee", Side::Heroes),
        combatant("goblin_1", "goblin", Side::Enemies),
    ]
}

fn line(
    seq: u64,
    kind: &str,
    actor: &str,
    cue: Option<CueView>,
    shots: &[(&str, bool)],
) -> FeedLine {
    FeedLine {
        seq,
        kind: kind.to_owned(),
        text: String::new(),
        actor: Some(actor.to_owned()),
        target: shots.first().map(|(target, _)| (*target).to_owned()),
        path: Vec::new(),
        shots: shots
            .iter()
            .map(|(target, hit)| ShotView {
                target: (*target).to_owned(),
                cover: CoverView::None,
                hit: Some(*hit),
                critical: false,
            })
            .collect(),
        area: None,
        cue,
        motions: Vec::new(),
    }
}

fn cue(kind: CueKind, attack: Option<&str>, spell: Option<&str>, damage_type: &str) -> CueView {
    CueView {
        kind,
        spell: spell.map(str::to_owned),
        attack: attack.map(str::to_owned),
        damage_type: Some(damage_type.to_owned()),
        condition: None,
        from: None,
        to: None,
        thrown: false,
        heavy: false,
        feature: None,
    }
}

fn part(seq: u64, part: &str, at_ms: f64, hit: Option<bool>) -> VfxLogEntry {
    VfxLogEntry {
        seq,
        recipe: String::new(),
        part: part.to_owned(),
        phase: VfxPhase::Start,
        at_ms,
        duration_ms: 300.0,
        hit,
        play_ms: None,
    }
}

fn landing(
    seq: u64,
    kind: LandingKind,
    target: &str,
    at_ms: f64,
    hit: bool,
    critical: bool,
) -> Landing {
    Landing {
        seq,
        kind,
        target: Some(target.to_owned()),
        at_ms,
        hit: Some(hit),
        critical,
        family: 0,
        point: [1.0, 0.0, 1.0],
    }
}

/// The effect sounds of feed line `seq` due by a far horizon, as (sound, moment), without the
/// cries (those are by chance).
fn effects_of(director: &mut CueDirector, seq: u64) -> Vec<(String, f64)> {
    director
        .due(1.0e9, 0.0)
        .into_iter()
        .filter(|play| {
            play.seq == Some(seq) && !["effort", "pain", "retort", "snarl"].contains(&play.cause)
        })
        .map(|play| (play.sound, play.at_ms))
        .collect()
}

/// The sounds due by a far horizon, as (sound, moment) without the ambience one-shots.
fn heard(director: &mut CueDirector) -> Vec<(String, f64)> {
    director
        .due(1.0e9, 0.0)
        .into_iter()
        .filter(|play| play.cause != "ambience")
        .map(|play| (play.sound, play.at_ms))
        .collect()
}

#[test]
fn the_shipped_library_validates_and_a_missing_sound_is_refused() {
    let mut manifest = sounds();
    manifest.validate().expect("the shipped manifest is whole");
    manifest.melee_classes.get_mut("blade").expect("blade").hit = "no_such_sound".to_owned();
    assert!(matches!(
        manifest.validate(),
        Err(AudioManifestError::Unknown { missing, .. }) if missing == "no_such_sound"
    ));
}

#[test]
fn a_blade_hit_sounds_on_its_impact_frame_and_a_critical_adds_its_stinger() {
    let mut director = director();
    let attack = line(
        1,
        "attack_roll",
        "hero-1",
        Some(cue(CueKind::Melee, Some("longsword"), None, "slashing")),
        &[("goblin_1", true)],
    );
    director.read(&[&attack], &party(), 1000.0);
    director.parts(&[part(1, "blow", 1160.0, Some(true))]);
    director.landings(&[landing(
        1,
        LandingKind::Strike,
        "goblin_1",
        1260.0,
        true,
        true,
    )]);
    let heard = heard(&mut director);
    assert!(
        heard.contains(&("blade_swing".to_owned(), 1160.0)),
        "{heard:?}"
    );
    assert!(
        heard.contains(&("blade_hit".to_owned(), 1260.0)),
        "the impact, not the read"
    );
    assert!(heard.contains(&("stinger_critical".to_owned(), 1260.0)));
}

#[test]
fn a_melee_miss_sounds_one_swing_then_its_glance_never_the_miss_twice() {
    let mut director = director();
    let swing = line(
        2,
        "attack_roll",
        "hero-1",
        Some(cue(CueKind::Melee, Some("mace"), None, "bludgeoning")),
        &[("goblin_1", false)],
    );
    director.read(&[&swing], &party(), 0.0);
    // As the stage logs a miss: the blow part (hit false), then its strike landing.
    director.parts(&[part(2, "blow", 100.0, Some(false))]);
    director.landings(&[landing(
        2,
        LandingKind::Strike,
        "goblin_1",
        280.0,
        false,
        false,
    )]);
    assert_eq!(
        effects_of(&mut director, 2),
        vec![
            ("heavy_swing".to_owned(), 100.0),
            ("melee_miss".to_owned(), 280.0)
        ]
    );
}

#[test]
fn a_bite_bites() {
    let mut director = director();
    let bite = line(
        3,
        "attack_roll",
        "goblin_1",
        Some(cue(CueKind::Melee, Some("bite"), None, "piercing")),
        &[("hero-1", true)],
    );
    director.read(&[&bite], &party(), 0.0);
    director.landings(&[landing(
        3,
        LandingKind::Strike,
        "hero-1",
        500.0,
        true,
        false,
    )]);
    let heard = heard(&mut director);
    assert!(heard.contains(&("bite".to_owned(), 500.0)), "{heard:?}");
}

#[test]
fn three_darts_share_impact_energy_without_delaying_any_landing() {
    let mut director = director();
    let volley = line(
        41,
        "spell",
        "hero-1",
        Some(cue(CueKind::Ranged, None, Some("magic_missile"), "force")),
        &[("goblin_1", true); 3],
    );
    director.read(&[&volley], &party(), 0.);
    let times = [480., 570., 660.];
    director
        .landings(&times.map(|at| landing(41, LandingKind::Strike, "goblin_1", at, true, false)));
    let impacts: Vec<_> = director
        .due(700., 0.)
        .into_iter()
        .filter(|play| play.cause == "strike")
        .collect();
    assert_eq!(
        impacts.iter().map(|play| play.at_ms).collect::<Vec<_>>(),
        times
    );
    let power: f32 = impacts
        .iter()
        .map(|play| 10f32.powf(play.gain_db / 10.))
        .sum();
    assert!((power - 1.).abs() < 0.01, "combined energy {power}");
}

#[test]
fn a_spell_bolt_whose_cast_sounds_like_its_impact_sounds_only_its_impact() {
    let mut director = director();
    let bolt = |seq, spell, damage_type| {
        line(
            seq,
            "attack_roll",
            "hero-1",
            Some(cue(CueKind::Ranged, None, Some(spell), damage_type)),
            &[("goblin_1", true)],
        )
    };
    let (guiding, fire) = (
        bolt(38, "guiding_bolt", "radiant"),
        bolt(39, "fire_bolt", "fire"),
    );
    director.read(&[&guiding, &fire], &party(), 0.0);
    director.parts(&[
        part(38, "projectile", 100.0, Some(true)),
        part(39, "projectile", 2100.0, Some(true)),
    ]);
    director.landings(&[
        landing(38, LandingKind::Strike, "goblin_1", 900.0, true, false),
        landing(39, LandingKind::Strike, "goblin_1", 2900.0, true, false),
    ]);
    let due = director.due(1.0e9, 0.0);
    let of = |seq| -> Vec<(String, f64)> {
        due.iter()
            .filter(|play| play.seq == Some(seq) && play.cause != "pain")
            .map(|play| (play.sound.clone(), play.at_ms))
            .collect()
    };
    assert_eq!(of(38), vec![("radiant_chime".to_owned(), 900.0)]);
    assert_eq!(
        of(39),
        vec![
            ("fire_cast".to_owned(), 2100.0),
            ("fire_impact".to_owned(), 2900.0)
        ],
        "a distinct launch keeps its sound"
    );
}

#[test]
fn a_critical_sounds_once_on_its_dice_moment_and_not_again_on_its_strike() {
    let mut director = director();
    let attack = line(
        71,
        "attack_roll",
        "hero-1",
        Some(cue(CueKind::Melee, Some("longsword"), None, "slashing")),
        &[("goblin_1", true)],
    );
    director.read(&[&attack], &party(), 1000.0);
    director.landings(&[landing(
        71,
        LandingKind::Strike,
        "goblin_1",
        1260.0,
        true,
        true,
    )]);
    let stinger = director.dice(71, DiceCue::Critical, 1050.0);
    assert_eq!(stinger.sound, "stinger_critical");
    assert_eq!(
        effects_of(&mut director, 71),
        vec![("blade_hit".to_owned(), 1260.0)],
        "the strike adds no second stinger"
    );
}

#[test]
fn a_miss_never_lands_with_the_sound_it_was_sent_with() {
    let manifest = sounds();
    let files = |id: &str| manifest.sounds[id].files.clone();
    let shared = |left: &str, right: &str| {
        files(left)
            .into_iter()
            .filter(|file| files(right).contains(file))
            .collect::<Vec<_>>()
    };
    for (class, melee) in &manifest.melee_classes {
        assert_ne!(melee.swing, melee.miss, "melee {class}");
        assert_eq!(
            shared(&melee.swing, &melee.miss),
            Vec::<String>::new(),
            "{class}"
        );
    }
    for (class, ranged) in &manifest.ranged_classes {
        for landing in [&ranged.hit, &ranged.miss] {
            assert_eq!(
                shared(&ranged.launch, landing),
                Vec::<String>::new(),
                "{class}"
            );
        }
    }
}

#[test]
fn a_bow_releases_on_launch_and_a_miss_lands_as_a_miss() {
    let mut director = director();
    let shot = line(
        4,
        "attack_roll",
        "hero-1",
        Some(cue(CueKind::Ranged, Some("longbow"), None, "piercing")),
        &[("goblin_1", false)],
    );
    director.read(&[&shot], &party(), 0.0);
    director.parts(&[part(4, "missile", 300.0, Some(false))]);
    director.landings(&[landing(
        4,
        LandingKind::Strike,
        "goblin_1",
        800.0,
        false,
        false,
    )]);
    let heard = heard(&mut director);
    assert!(
        heard.contains(&("bow_release".to_owned(), 300.0)),
        "{heard:?}"
    );
    assert!(
        heard.contains(&("arrow_miss".to_owned(), 800.0)),
        "{heard:?}"
    );
}

#[test]
fn a_fireball_casts_once_and_bursts_once_on_its_release() {
    let mut director = director();
    let fireball = line(
        5,
        "spell_cast",
        "hero-1",
        Some(cue(CueKind::Area, None, Some("fireball"), "fire")),
        &[],
    );
    director.read(&[&fireball], &party(), 0.0);
    director.parts(&[
        part(5, "glow", 100.0, None),
        part(5, "projectile", 400.0, None),
    ]);
    let mut release = landing(
        5,
        LandingKind::Release { targets: 2 },
        "goblin_1",
        900.0,
        true,
        false,
    );
    release.target = None;
    director.landings(&[
        release,
        landing(5, LandingKind::Strike, "goblin_1", 1020.0, true, false),
        landing(5, LandingKind::Strike, "hero-1", 1020.0, true, false),
    ]);
    assert_eq!(
        effects_of(&mut director, 5),
        vec![
            ("fire_cast".to_owned(), 100.0),
            ("fire_impact".to_owned(), 900.0)
        ],
        "one cast, then one burst: its touch on each creature adds none"
    );
}

#[test]
fn a_death_falls_after_the_blow_that_felled_it_and_without_one_shortly_after_the_read() {
    let mut director = director();
    let attack = line(
        6,
        "attack_roll",
        "hero-1",
        Some(cue(CueKind::Melee, Some("longsword"), None, "slashing")),
        &[("goblin_1", true)],
    );
    let died = line(7, "died", "goblin_1", None, &[]);
    director.read(&[&attack, &died], &party(), 1000.0);
    director.landings(&[landing(
        6,
        LandingKind::Strike,
        "goblin_1",
        1400.0,
        true,
        false,
    )]);
    let heard = heard(&mut director);
    let after = 1400.0 + AFTER_BLOW_MS;
    let thud = 1400.0 + BODY_FALL_CONTACT_MS;
    assert!(heard.contains(&("body_fall".to_owned(), thud)), "{heard:?}");
    assert!(
        heard.contains(&("voice_small_down".to_owned(), after)),
        "{heard:?}"
    );
    let mut director = self::director();
    director.read(&[&died], &party(), 2000.0);
    let heard = self::heard(&mut director);
    assert!(
        heard
            .iter()
            .any(|(sound, at)| sound == "body_fall" && *at > 2000.0 && *at < 2500.0)
    );
}

#[test]
fn a_boot_plays_once_on_the_actual_landing_frame() {
    let mut director = director();
    let contacts = [106., 398., 619., 1008.];
    let mut material = None;
    for (index, ms) in contacts.into_iter().enumerate() {
        let point = [index as f32, 0., 1.];
        director.plant("hero-1", 0., ms, index % 2 == 1, point);
        let beats: Vec<_> = director
            .due(ms, 0.)
            .into_iter()
            .filter(|play| play.cause == "step")
            .collect();
        assert_eq!(beats.len(), 1);
        assert_eq!(beats[0].at_ms, ms);
        assert_eq!(beats[0].anchor, crate::audio_cues::Anchor::Point(point));
        assert_eq!(
            &beats[0].sound,
            material.get_or_insert_with(|| beats[0].sound.clone())
        );
        assert!(beats[0].visual);
        assert!(director.due(ms, 0.).iter().all(|p| p.cause != "step"));
    }
    director.finish_steps("hero-1", 0., 1100., true);
    director.finish_steps("hero-1", 0., 1100., true);
    let gear: Vec<_> = director
        .due(2000., 0.)
        .into_iter()
        .filter(|p| p.cause == "gear" || p.cause == "step")
        .collect();
    assert_eq!(gear.len(), 1);
    assert_eq!(gear[0].sound, "gear_settle");
    assert_eq!(gear[0].at_ms, 1183.);
    for ms in [2110., 2400., 2700.] {
        director.plant("hero-1", 2000., ms, false, [0.; 3]);
    }
    director.finish_steps("hero-1", 2000., 2800., false);
    assert!(director.due(3100., 0.).iter().all(|p| p.cause != "gear"));
}

#[test]
fn turns_rounds_and_walks_have_their_sounds() {
    let mut director = director();
    let round = line(8, "round_start", "hero-1", None, &[]);
    let turn = line(9, "turn_start", "hero-1", None, &[]);
    director.read(&[&round, &turn], &party(), 50.0);
    director.walk("hero-1", 100.0, 3, STEP_MS);
    let heard = heard(&mut director);
    assert!(heard.contains(&("round_start".to_owned(), 50.0)));
    assert!(heard.contains(&("turn_chime".to_owned(), 50.0)));
    let steps: Vec<f64> = heard
        .iter()
        .filter(|(sound, _)| sound.starts_with("step_"))
        .map(|(_, at)| *at)
        .collect();
    assert_eq!(steps, vec![100.0, 100.0 + STEP_MS, 100.0 + 2.0 * STEP_MS]);
    let surface = &heard
        .iter()
        .find(|(sound, _)| sound.starts_with("step_"))
        .expect("a step")
        .0;
    assert!(
        ["step_grass", "step_stone", "step_rubble"].contains(&surface.as_str()),
        "the church's floors"
    );
}

#[test]
fn sounds_are_handed_out_when_due_in_order() {
    let mut director = director();
    let turn = line(10, "turn_start", "hero-1", None, &[]);
    director.read(&[&turn], &party(), 500.0);
    director.walk("hero-1", 600.0, 1, STEP_MS);
    let early: Vec<Play> = director.due(400.0, 50.0);
    assert!(
        early.iter().all(|play| play.cause == "ambience"),
        "nothing is due yet"
    );
    let due: Vec<String> = director
        .due(560.0, 60.0)
        .into_iter()
        .map(|play| play.sound)
        .collect();
    assert_eq!(due.first().map(String::as_str), Some("turn_chime"));
    assert!(
        due.iter().any(|sound| sound.starts_with("step_")),
        "the step is within the look-ahead"
    );
}

#[test]
fn one_creature_cries_one_cry_at_a_time() {
    let mut director = director();
    let attack = |seq| {
        line(
            seq,
            "attack_roll",
            "hero-1",
            Some(cue(CueKind::Melee, Some("longsword"), None, "slashing")),
            &[("goblin_1", true)],
        )
    };
    let (first, second) = (attack(11), attack(12));
    director.read(&[&first, &second], &party(), 0.0);
    for seq in 0..40 {
        let mut strike = landing(
            11,
            LandingKind::Strike,
            "goblin_1",
            100.0 + seq as f64,
            true,
            false,
        );
        strike.seq = if seq % 2 == 0 { 11 } else { 12 };
        director.landings(&[strike]);
    }
    let cries = heard(&mut director)
        .into_iter()
        .filter(|(sound, _)| sound.starts_with("voice_"))
        .count();
    assert_eq!(cries, 1, "40 blows within one cry's hold make one cry");
}

#[test]
fn variants_never_repeat_back_to_back() {
    let (mut variants, mut shuffle) = (Variants::default(), Shuffle::new(3));
    let mut last = variants.pick("blade_hit", 3, &mut shuffle);
    let mut seen = [false; 3];
    for _ in 0..200 {
        let next = variants.pick("blade_hit", 3, &mut shuffle);
        assert_ne!(next, last);
        seen[next] = true;
        last = next;
    }
    assert!(seen.iter().all(|seen| *seen), "every variant comes round");
    assert_eq!(variants.pick("single", 1, &mut shuffle), 0);
}

#[test]
fn overlapping_damage_rolls_share_one_felt_tumble_without_muting_their_contacts() {
    let mut limit = VoiceLimit::default();
    assert!(limit.admit(Bus::Sfx, "felt_roll", 0., 240.).is_ok());
    for at in [90., 180.] {
        assert_eq!(
            limit.admit(Bus::Sfx, "felt_roll", at, at + 240.),
            Err(DropReason::TooSoon)
        );
        assert!(limit.admit(Bus::Sfx, "force_thrum", at, at + 680.).is_ok());
    }
    assert!(limit.admit(Bus::Sfx, "felt_roll", 241., 481.).is_ok());
}

#[test]
fn a_bus_holds_its_most_voices_and_a_sound_does_not_double_on_itself() {
    let mut limit = VoiceLimit::default();
    assert_eq!(limit.admit(Bus::Sfx, "blade_hit", 0.0, 500.0), Ok(()));
    assert_eq!(
        limit.admit(Bus::Sfx, "blade_hit", 10.0, 510.0),
        Err(DropReason::TooSoon)
    );
    assert_eq!(limit.admit(Bus::Sfx, "blade_hit", 100.0, 600.0), Ok(()));
    for index in 0..most_voices(Bus::Voice) {
        let cry = format!("cry_{index}");
        assert_eq!(limit.admit(Bus::Voice, &cry, 0.0, 1000.0), Ok(()));
    }
    assert_eq!(
        limit.admit(Bus::Voice, "one_more", 10.0, 900.0),
        Err(DropReason::BusFull)
    );
    assert_eq!(
        limit.admit(Bus::Voice, "later", 1000.0, 1500.0),
        Ok(()),
        "ended voices free the bus"
    );
}

#[test]
fn ambience_one_shots_fall_at_random_within_their_ranges_sparse_and_never_together() {
    let set = sounds().ambience["church"].clone();
    let mut clock = AmbienceClock::new(set.clone());
    let mut shuffle = Shuffle::new(11);
    assert!(
        clock.due(0.0, &mut shuffle).is_empty(),
        "the first call only places them"
    );
    let mut plays: Vec<Play> = Vec::new();
    let mut now_ms = 0.0;
    while now_ms < 1_800_000.0 {
        now_ms += 250.0;
        plays.extend(clock.due(now_ms, &mut shuffle));
    }
    for pool in &set.one_shots {
        let times: Vec<f64> = plays
            .iter()
            .filter(|play| play.sound == pool.sound)
            .map(|play| play.at_ms)
            .collect();
        assert!(times.len() >= 3, "{} plays in half an hour", pool.sound);
        for pair in times.windows(2) {
            let gap_s = (pair[1] - pair[0]) / 1000.0;
            assert!(
                gap_s >= f64::from(pool.every_s[0]) - 0.3
                    && gap_s <= f64::from(pool.every_s[1]) * 3.0,
                "{} gap {gap_s}",
                pool.sound
            );
        }
    }
    let mut times: Vec<f64> = plays.iter().map(|play| play.at_ms).collect();
    times.sort_by(f64::total_cmp);
    assert!(
        times
            .windows(2)
            .all(|pair| pair[1] - pair[0] >= AMBIENCE_GAP_MS),
        "two one-shots never play within the gap"
    );
    let pans: Vec<f32> = plays
        .iter()
        .filter_map(|play| match play.anchor {
            Anchor::Pan(pan) => Some(pan),
            _ => None,
        })
        .collect();
    assert!(
        pans.iter().any(|pan| *pan < -0.3) && pans.iter().any(|pan| *pan > 0.3),
        "spread in stereo"
    );
}

#[test]
fn each_dice_beat_plays_its_sound_at_its_moment_in_the_middle() {
    let mut director = director();
    let manifest = sounds();
    let plays = [
        director.dice(4, DiceCue::Throw, 100.0),
        director.dice(4, DiceCue::Reveal, 900.0),
        director.dice(4, DiceCue::Critical, 950.0),
    ];
    let sounds: Vec<(&str, f64)> = plays
        .iter()
        .map(|play| (play.sound.as_str(), play.at_ms))
        .collect();
    assert_eq!(
        sounds,
        [
            (manifest.dice.throw.as_str(), 100.0),
            (manifest.dice.reveal.as_str(), 900.0),
            (manifest.dice.critical.as_str(), 950.0),
        ]
    );
    assert!(plays.iter().all(|play| play.anchor == Anchor::Pan(0.0)
        && play.seq == Some(4)
        && play.cause == "dice"));
}

#[test]
fn a_death_never_sounds_before_the_damage_die_that_decides_it_lands() {
    let mut director = director();
    let attack = line(
        6,
        "attack_roll",
        "hero-1",
        Some(cue(CueKind::Melee, Some("longsword"), None, "slashing")),
        &[("goblin_1", true)],
    );
    let damage = line(7, "damage", "hero-1", None, &[]);
    let died = line(8, "died", "goblin_1", None, &[]);
    // The attack die lands at 1400, the damage die at 3400; the blow lands at 1400.
    director.set_landed(vec![(6, 1400.0), (7, 3400.0)]);
    director.read(&[&attack, &damage, &died], &party(), 1000.0);
    director.landings(&[landing(
        6,
        LandingKind::Strike,
        "goblin_1",
        1400.0,
        true,
        false,
    )]);
    let heard = heard(&mut director);
    let thud = 3400.0 + BODY_FALL_CONTACT_MS;
    assert!(heard.contains(&("body_fall".to_owned(), thud)), "{heard:?}");
}

#[test]
fn long_strides_have_two_footfalls_and_a_light_stop() {
    let mut d = director();
    d.read(&[], &party(), 0.);
    d.walk("hero-1", 10., 2, 900.);
    let due = d.due(2000., 0.);
    assert_eq!(
        due.iter()
            .filter(|p| p.cause == "step")
            .map(|p| p.at_ms)
            .collect::<Vec<_>>(),
        [10., 460., 910., 1360.]
    );
    assert_eq!(due.iter().filter(|p| p.cause == "gear").count(), 1);
}

#[test]
fn bows_draw_release_and_pass_in_order_then_a_miss_can_be_answered_once() {
    let mut d = director();
    let attack = line(
        3,
        "attack_roll",
        "hero-1",
        Some(cue(CueKind::Ranged, Some("longbow"), None, "piercing")),
        &[("goblin_1", false)],
    );
    d.read(&[&attack], &party(), 0.);
    d.landings(&[landing(
        3,
        LandingKind::Strike,
        "goblin_1",
        1600.,
        false,
        false,
    )]);
    d.parts(&[part(3, "missile", 1200., Some(false))]);
    let due = d.due(2500., 0.);
    assert_eq!(
        due.iter()
            .filter(|p| matches!(p.cause, "draw" | "missile" | "flight" | "strike"))
            .map(|p| p.sound.as_str())
            .collect::<Vec<_>>(),
        ["bow_draw", "bow_release", "arrow_flight", "arrow_miss"]
    );
    let answer = due.iter().find(|p| p.cause == "retort").unwrap();
    assert!(matches!(
        answer.sound.as_str(),
        "goblin_cackle" | "taunt_small"
    ));
    assert_eq!(answer.anchor, Anchor::Combatant("goblin_1".into()));
    assert!(answer.at_ms > 1600.);
    d.landings(&[landing(
        3,
        LandingKind::Strike,
        "hero-1",
        3900.,
        false,
        false,
    )]);
    assert!(d.due(5000., 0.).iter().all(|p| p.cause != "retort"));
}

#[test]
fn only_substantial_downward_contacts_make_a_die_tap() {
    use crate::audio_cues::die_contact;
    assert_eq!(die_contact([367, 267, 305]), Some(1.));
    assert_eq!(die_contact([301, 298, 300]), None);
    assert_eq!(die_contact([491, 416, 448]), None);
    assert_eq!(die_contact([356, 320, 302]), None);
}

#[test]
fn critical_stinger_cooldown_is_shared_across_dice_and_strike_paths() {
    let mut d = director();
    let sword = || Some(cue(CueKind::Melee, Some("longsword"), None, "slashing"));
    let a1 = line(10, "attack_roll", "hero-1", sword(), &[("goblin_1", true)]);
    let a2 = line(11, "attack_roll", "hero-1", sword(), &[("goblin_1", true)]);
    let a3 = line(12, "attack_roll", "hero-1", sword(), &[("goblin_1", true)]);
    let a4 = line(13, "attack_roll", "hero-1", sword(), &[("goblin_1", true)]);
    d.read(&[&a1, &a2, &a3, &a4], &party(), 1000.0);
    // Dice crit at 1000 ms plays the critical stinger.
    let first = d.dice(10, DiceCue::Critical, 1000.0);
    assert_eq!(first.sound, "stinger_critical");
    // Strike crit 5999 ms later is suppressed by the shared actor cooldown.
    d.landings(&[landing(
        11,
        LandingKind::Strike,
        "goblin_1",
        6999.0,
        true,
        true,
    )]);
    let during = d.due(8000.0, 0.0);
    assert!(
        during.iter().all(|p| p.sound != "stinger_critical"),
        "expected cooldown suppression at +5999 ms, got {during:?}"
    );
    // Strike crit at +6000 ms (7000 ms) sounds again.
    d.landings(&[landing(
        12,
        LandingKind::Strike,
        "goblin_1",
        7000.0,
        true,
        true,
    )]);
    let after = d.due(8000.0, 0.0);
    assert!(
        after.iter().any(|p| p.sound == "stinger_critical"),
        "expected stinger after 6000 ms cooldown, got {after:?}"
    );
    // Dice crit 3000 ms after the strike crit (10000 ms) falls back to the normal reveal sound.
    let suppressed_dice = d.dice(13, DiceCue::Critical, 10000.0);
    assert_ne!(suppressed_dice.sound, "stinger_critical");
}
