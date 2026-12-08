use crate::vfx::{Form, Look, Model, Timing};
use crate::vfx_play::{Aim, FLASH_MS, Place, STAGGER_MS, Staged, StagedArea, VfxPlay};
use crate::wire::{AreaView, VfxLogEntry, VfxPhase};

/// A frame every this many milliseconds: the page's 30 frames a second.
const FRAME_MS: f64 = 1000.0 / 30.0;

fn place(x: f32, z: f32) -> Place {
    Place {
        base: [x, 0.0, z],
        eye: [x, 1.6, z],
        height_m: 1.8,
    }
}

fn look(form: Form, timing: Timing, model: Option<Model>) -> Look {
    Look {
        recipe: format!("test/{}/fire", form.key()),
        form,
        family: "fire".to_owned(),
        timing,
        model,
    }
}

fn bolt() -> Timing {
    Timing {
        windup_ms: 250.0,
        speed_mps: 14.0,
        min_travel_ms: 380.0,
        max_travel_ms: 900.0,
        impact_ms: 600.0,
        ..Timing::default()
    }
}

fn shot(seq: u64, look: Look, hit: Option<bool>) -> Staged {
    Staged {
        seq,
        look,
        family: 0,
        actor: Some(("archer".to_owned(), place(0.0, 0.0))),
        aims: vec![Aim {
            id: "goblin".to_owned(),
            place: place(6.0, 0.0),
            hit,
            critical: false,
        }],
        area: None,
        from: None,
        to: None,
        ready_ms: 1000.0,
    }
}

/// Plays `play` frame by frame from `from_ms` until nothing is left, returning its log.
fn run(play: &mut VfxPlay, from_ms: f64) -> Vec<VfxLogEntry> {
    let mut now = from_ms;
    let mut log = Vec::new();
    while play.any() && now < from_ms + 20_000.0 {
        play.build(now, now - FRAME_MS);
        log.extend(play.take_log());
        now += FRAME_MS;
    }
    assert!(!play.any(), "every effect ends");
    log
}

fn first(log: &[VfxLogEntry], part: &str, phase: VfxPhase) -> VfxLogEntry {
    log.iter()
        .find(|entry| entry.part == part && entry.phase == phase)
        .unwrap_or_else(|| panic!("no {part} {phase:?} in {log:#?}"))
        .clone()
}

#[test]
fn a_hit_launches_after_the_wind_up_flies_at_least_its_least_travel_and_flashes_its_target() {
    let mut play = VfxPlay::default();
    play.add(&shot(1, look(Form::Bolt, bolt(), None), Some(true)));
    let log = run(&mut play, 1000.0);
    let flight = first(&log, "projectile", VfxPhase::Start);
    assert!(flight.at_ms >= 1250.0 && flight.at_ms < 1250.0 + FRAME_MS);
    // Six metres from hand to chest at 14 m/s.
    let flown_ms = 6000.0 / 14.0;
    assert!((flight.duration_ms - flown_ms).abs() < 0.1);
    let impact = first(&log, "impact", VfxPhase::Start);
    assert!((impact.at_ms - (1250.0 + flown_ms)).abs() < FRAME_MS);
    assert_eq!(impact.hit, Some(true));
    let ended = first(&log, "impact", VfxPhase::End);
    assert!((ended.duration_ms - 600.0).abs() <= FRAME_MS + 1.0);
    assert!(log.iter().all(|entry| entry.recipe == "test/bolt/fire"));

    let mut play = VfxPlay::default();
    play.add(&shot(1, look(Form::Bolt, bolt(), None), Some(true)));
    let landed_ms = 1250.0 + flown_ms;
    assert_eq!(play.flash("goblin", landed_ms - 1.0), 0.0);
    assert!(play.flash("goblin", landed_ms + 10.0) > 0.9);
    assert_eq!(play.flash("goblin", landed_ms + FLASH_MS + 1.0), 0.0);

    // A short shot still flies its least travel.
    let mut play = VfxPlay::default();
    let mut close = shot(1, look(Form::Bolt, bolt(), None), Some(true));
    close.aims[0].place = place(2.0, 0.0);
    play.add(&close);
    let log = run(&mut play, 1000.0);
    assert_eq!(
        first(&log, "projectile", VfxPhase::Start).duration_ms,
        380.0
    );
}

#[test]
fn a_miss_strikes_the_floor_past_its_target_and_flashes_nothing() {
    let mut play = VfxPlay::default();
    play.add(&shot(2, look(Form::Bolt, bolt(), None), Some(false)));
    assert!((1000..3000).all(|at| play.flash("goblin", f64::from(at)) == 0.0));
    // On the frame it lands the impact's quads lie past the target, low by the floor.
    let mut now = 1000.0;
    let frame = loop {
        let frame = play.build(now, now - FRAME_MS);
        if play
            .take_log()
            .iter()
            .any(|entry| entry.part == "miss_impact")
        {
            break frame;
        }
        now += FRAME_MS;
        assert!(now < 5000.0, "the miss lands");
    };
    let (x, y) = frame
        .quads
        .iter()
        .fold((f32::MIN, f32::MAX), |(x, y), vertex| {
            (x.max(vertex[0]), y.min(vertex[1]))
        });
    assert!(x > 6.0 + 1.0, "the miss lands beyond the target, at x {x}");
    assert!(y < 0.6, "the miss lands by the floor, at y {y}");
    let log = run(&mut play, now + FRAME_MS);
    assert!(
        log.iter()
            .any(|entry| entry.part == "miss_impact" && entry.hit == Some(false))
    );
}

#[test]
fn one_actors_effects_launch_one_after_another() {
    let mut play = VfxPlay::default();
    play.add(&shot(3, look(Form::Bolt, bolt(), None), Some(true)));
    play.add(&shot(4, look(Form::Bolt, bolt(), None), Some(true)));
    let log = run(&mut play, 1000.0);
    let launches: Vec<f64> = log
        .iter()
        .filter(|entry| entry.part == "projectile" && entry.phase == VfxPhase::Start)
        .map(|entry| entry.at_ms)
        .collect();
    assert_eq!(launches.len(), 2);
    assert!(launches[1] - launches[0] >= STAGGER_MS - FRAME_MS);
}

#[test]
fn darts_fly_their_count_at_each_target_and_a_missile_keeps_its_shape_between_frames() {
    let darts = Timing { count: 3, ..bolt() };
    let mut play = VfxPlay::default();
    play.add(&shot(5, look(Form::Darts, darts, None), Some(true)));
    let log = run(&mut play, 1000.0);
    let flown = log
        .iter()
        .filter(|entry| entry.part == "projectile" && entry.phase == VfxPhase::Start)
        .count();
    assert_eq!(flown, 3);

    let mut play = VfxPlay::default();
    play.add(&shot(
        6,
        look(Form::Missile, bolt(), Some(Model::Dagger)),
        Some(true),
    ));
    let frame = play.build(1400.0, 1400.0 - FRAME_MS);
    assert!(!frame.missiles.is_empty());
    assert_eq!(frame.missiles.len(), frame.missiles_before.len());
    assert_eq!(
        frame.quads.len(),
        6,
        "a physical missile is a model with one faint streak"
    );
}

#[test]
fn a_burst_away_from_its_caster_flies_there_first_then_opens_and_flashes_its_creatures() {
    let burst = Timing {
        windup_ms: 300.0,
        speed_mps: 16.0,
        min_travel_ms: 350.0,
        max_travel_ms: 900.0,
        hold_ms: 700.0,
        fade_ms: 600.0,
        ..Timing::default()
    };
    let area = StagedArea {
        view: AreaView {
            shape: "sphere".to_owned(),
            origin: [6, 0],
            origin_h_m: 0.0,
            size_ft: 20,
            squares: vec![[5, 0], [6, 0], [7, 0]],
            damage_type: Some("fire".to_owned()),
        },
        origin: [9.0, 0.0, 0.0],
        squares: vec![[7.6, 0.0, 0.0], [9.0, 0.0, 0.0], [10.4, 0.0, 0.0]],
        square_m: 1.524,
    };
    let staged = Staged {
        area: Some(area),
        ..shot(7, look(Form::Burst, burst, None), None)
    };
    let mut play = VfxPlay::default();
    play.add(&staged);
    let log = run(&mut play, 1000.0);
    let bead = first(&log, "projectile", VfxPhase::Start);
    let opened = first(&log, "area", VfxPhase::Start);
    assert!((opened.at_ms - (bead.at_ms + bead.duration_ms)).abs() <= FRAME_MS);
    assert_eq!(opened.duration_ms, 1300.0);
    assert!(
        log.iter().any(|entry| entry.part == "glow"),
        "the caster glows as it casts"
    );
    assert!(
        play.flash("goblin", opened.at_ms + 130.0) == 0.0,
        "ended effects flash nothing"
    );

    let mut play = VfxPlay::default();
    play.add(&staged);
    let flash_at = opened.at_ms + 120.0 + 10.0;
    assert!(play.flash("goblin", flash_at) > 0.0);
}
