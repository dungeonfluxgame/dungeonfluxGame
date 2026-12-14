use crate::feel::{CameraFeel, Feel, FeelSettings, Kick, smooth_noise};

fn hit(share: f32, critical: bool) -> Kick {
    Kick::Hit {
        share,
        critical,
        rumble: false,
    }
}

/// Advances `feel` frame by frame (30 a second) from `from_ms` to `to_ms`; returns the last
/// stage clock.
fn run(feel: &mut CameraFeel, from_ms: f64, to_ms: f64) -> f64 {
    let mut at = from_ms;
    let mut stage = feel.advance(at);
    while at < to_ms {
        at = (at + 1000.0 / 30.0).min(to_ms);
        stage = feel.advance(at);
    }
    stage
}

#[test]
fn a_kick_waits_for_the_stage_clock_and_a_heavier_hit_shakes_harder() {
    let mut feel = CameraFeel::new(FeelSettings::default());
    feel.advance(0.0);
    feel.add(500.0, hit(0.1, false));
    run(&mut feel, 0.0, 450.0);
    assert_eq!(feel.trauma(), 0.0, "nothing before its time");
    run(&mut feel, 450.0, 520.0);
    let light = feel.trauma();
    assert!(light > 0.2, "a hit shakes when it lands: {light}");

    let mut heavy = CameraFeel::new(FeelSettings::default());
    heavy.advance(0.0);
    heavy.add(500.0, hit(0.6, true));
    run(&mut heavy, 0.0, 520.0);
    assert!(
        heavy.trauma() > light * 1.5,
        "a heavy critical shakes harder"
    );
    run(&mut heavy, 520.0, 2500.0);
    assert_eq!(heavy.trauma(), 0.0, "the shake dies away");
}

#[test]
fn a_kick_after_a_long_frame_still_starts_whole() {
    let mut feel = CameraFeel::new(FeelSettings::default());
    feel.advance(0.0);
    feel.add(100.0, hit(0.6, true));
    // One stalled frame reaches the kick; its stall must not wear the new shake down.
    feel.advance(700.0);
    assert!(
        feel.trauma() > 0.9,
        "the shake starts whole: {}",
        feel.trauma()
    );
    let log = feel.take_log();
    assert!(
        !log.iter()
            .any(|event| event.part == "shake" && !event.start),
        "the shake does not end the frame it starts"
    );
}

#[test]
fn the_shake_is_smooth_noise_not_jitter() {
    let mut largest_step: f32 = 0.0;
    let mut previous = smooth_noise(0.0, 1.0);
    for step in 1..=2000 {
        let value = smooth_noise(step as f32 * 0.01, 1.0);
        assert!((-1.0..=1.0).contains(&value));
        largest_step = largest_step.max((value - previous).abs());
        previous = value;
    }
    assert!(
        largest_step < 0.05,
        "neighbouring samples stay close: {largest_step}"
    );
}

#[test]
fn a_critical_hit_stops_the_stage_clock_briefly_then_it_catches_up() {
    let settings = FeelSettings::default();
    let mut feel = CameraFeel::new(settings);
    feel.advance(0.0);
    feel.add(100.0, hit(0.2, true));
    let stage = run(&mut feel, 0.0, 120.0);
    let stopped_at = run(
        &mut feel,
        120.0,
        120.0 + f64::from(settings.hit_stop_ms) * 0.8,
    );
    assert!(
        stopped_at - stage < 15.0,
        "the clock nearly stops: {stage} -> {stopped_at}"
    );
    let caught_up = run(&mut feel, 200.0, 3000.0);
    assert_eq!(caught_up, 3000.0, "it catches the page's clock up");
    let log = feel.take_log();
    let stop = log
        .iter()
        .find(|event| event.part == "hit_stop" && !event.start)
        .expect("the hit-stop is logged");
    assert!((stop.duration_ms - f64::from(settings.hit_stop_ms)).abs() < 40.0);
    assert!(log.iter().any(|event| event.part == "punch_in"));
}

#[test]
fn a_hit_stop_takes_its_own_time_from_the_stage_not_whole_frames() {
    let settings = FeelSettings::default();
    let mut feel = CameraFeel::new(settings);
    feel.advance(0.0);
    feel.add(0.0, hit(0.2, true));
    // Long frames, so a stop rounded up to whole frames would lose far more than its length.
    let mut at = 0.0;
    let mut least_behind_ms: f64 = 0.0;
    while at < 400.0 {
        at += 45.0;
        let stage = feel.advance(at);
        least_behind_ms = least_behind_ms.max(at - stage);
    }
    let stop_ms = f64::from(settings.hit_stop_ms);
    assert!(
        least_behind_ms <= stop_ms,
        "the stage falls {least_behind_ms} ms behind for a {stop_ms} ms stop"
    );
    assert!(
        least_behind_ms > stop_ms * 0.8,
        "the stop still holds the stage"
    );
}

#[test]
fn a_light_hit_does_not_stop_the_clock_and_a_heal_breathes_without_shaking() {
    let mut feel = CameraFeel::new(FeelSettings::default());
    feel.advance(0.0);
    feel.add(0.0, hit(0.05, false));
    feel.add(0.0, Kick::Heal);
    assert_eq!(run(&mut feel, 0.0, 500.0), 500.0);
    let breathing = feel.feel(500.0);
    assert!(breathing.distance_scale < 1.0, "the heal dollies in softly");
    assert!(breathing.distance_scale > 0.9);

    let mut healed = CameraFeel::new(FeelSettings::default());
    healed.advance(0.0);
    healed.add(0.0, Kick::Heal);
    run(&mut healed, 0.0, 200.0);
    assert_eq!(healed.trauma(), 0.0, "a heal never shakes");
}

#[test]
fn a_death_slows_the_clock_takes_out_colour_and_asks_for_a_beat_on_the_fallen() {
    let mut feel = CameraFeel::new(FeelSettings::default());
    feel.advance(0.0);
    feel.add(
        0.0,
        Kick::Death {
            id: "goblin_1".to_owned(),
        },
    );
    let stage = run(&mut feel, 0.0, 400.0);
    assert!(stage < 300.0, "the beat slows the stage: {stage}");
    assert!(feel.feel(400.0).desaturate > 0.3);
    assert_eq!(feel.take_fallen(), vec!["goblin_1".to_owned()]);
    run(&mut feel, 400.0, 6000.0);
    assert_eq!(feel.feel(6000.0), Feel::STILL);
}

#[test]
fn turned_off_the_feel_keeps_the_camera_still_and_the_clock_true() {
    let mut feel = CameraFeel::new(FeelSettings {
        enabled: false,
        ..FeelSettings::default()
    });
    feel.advance(0.0);
    feel.add(0.0, hit(1.0, true));
    assert_eq!(run(&mut feel, 0.0, 300.0), 300.0);
    assert_eq!(feel.feel(300.0), Feel::STILL);
}

#[test]
fn a_pending_midpoint_dolly_cannot_pull_a_long_lens_off_the_next_archer() {
    let mut feel = CameraFeel::new(FeelSettings::default());
    feel.advance(0.);
    feel.add(
        100.,
        Kick::TwoShot {
            from: [-11., 1.2, 0.],
            to: [2., 1.0, 7.5],
            hold_ms: 1800.,
        },
    );
    for i in 1..=105 {
        let now = i as f64 * 1000. / 30.;
        feel.advance(now);
        let mut sample = feel.feel(now);
        sample.roll = 0.02;
        let shot = sample.for_camera(true, 1.);
        assert_eq!(shot.shot, None);
        assert_eq!(shot.roll, 0.02);
        if (800.0..1200.).contains(&now) {
            assert!(sample.for_camera(false, 0.5).shot.unwrap().weight > 0.49);
        }
    }
}

#[test]
fn a_two_shot_eases_in_holds_through_the_blow_and_eases_back_without_a_cut() {
    let mut feel = CameraFeel::new(FeelSettings::default());
    feel.advance(0.0);
    feel.add(
        100.0,
        Kick::TwoShot {
            from: [0.0, 1.2, 0.0],
            to: [3.0, 1.0, 0.0],
            hold_ms: 1000.0,
        },
    );
    let mut at = 0.0;
    let mut previous = 0.0_f32;
    let mut steepest = 0.0_f32;
    let mut weights = Vec::new();
    while at < 3200.0 {
        at += 1000.0 / 30.0;
        feel.advance(at);
        let weight = feel.feel(at).shot.map_or(0.0, |shot| shot.weight);
        steepest = steepest.max((weight - previous).abs());
        previous = weight;
        weights.push((at, weight));
    }
    let weight_at = |ms: f64| {
        weights
            .iter()
            .find(|(at, _)| *at >= ms)
            .map_or(0.0, |(_, weight)| *weight)
    };
    assert!(
        weight_at(300.0) < 0.6,
        "it eases in, not cuts: {}",
        weight_at(300.0)
    );
    assert!(weight_at(700.0) > 0.99, "in by 550 ms");
    assert!(weight_at(1600.0) > 0.99, "held through the blow");
    assert!(
        weight_at(2400.0) > 0.05 && weight_at(2400.0) < 0.95,
        "easing back"
    );
    assert_eq!(weight_at(2700.0), 0.0, "back by its end");
    // No frame moves it more than a tenth of the way: a glide a person follows.
    assert!(steepest < 0.1, "steepest step {steepest}");
    let shot = feel.feel(1500.0);
    assert_eq!(shot.shot, None, "played out by the time asked again");
    let log = feel.take_log();
    let started = log
        .iter()
        .find(|event| event.part == "two_shot" && event.start)
        .expect("a two_shot start");
    assert!((started.duration_ms - (550.0 + 1000.0 + 1000.0)).abs() < 1.0);
    assert!(
        log.iter()
            .any(|event| event.part == "two_shot" && !event.start)
    );
}

#[test]
fn a_slow_motion_beat_slows_the_stage_clock_for_under_half_a_second() {
    let mut feel = CameraFeel::new(FeelSettings::default());
    feel.advance(0.0);
    feel.add(200.0, Kick::SlowMotion);
    run(&mut feel, 0.0, 250.0);
    let before = feel.stage_ms();
    run(&mut feel, 250.0, 550.0);
    let slowed = feel.stage_ms() - before;
    assert!(
        slowed < 160.0,
        "300 ms of page time moved the stage {slowed} ms"
    );
    let log = feel.take_log();
    let beat = log
        .iter()
        .find(|event| event.part == "slow_motion" && event.start)
        .expect("a slow_motion start");
    assert!(
        (300.0..=600.0).contains(&beat.duration_ms),
        "{}",
        beat.duration_ms
    );
    // The clock catches up afterwards.
    let page = run(&mut feel, 550.0, 3000.0);
    assert!((page - 3000.0).abs() < 1.0, "caught up: {page}");
}
