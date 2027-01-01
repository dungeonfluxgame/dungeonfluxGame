use crate::director::{Director, Focus};
use crate::follow::Pose;
use crate::wire::FollowSettings;

fn settings() -> FollowSettings {
    FollowSettings {
        enabled: true,
        glide_s: 0.8,
        resume_s: 4.0,
        margin_m: 2.0,
    }
}

#[test]
fn cast_portraits_hold_until_the_next_camera_command() {
    let mut director = Director::new(settings());
    director.hold_portrait("actor".to_owned(), 0.);
    assert_eq!(
        director.current(30_000.),
        &Focus::Combatant("actor".to_owned())
    );
    assert!(!director.filming_fall());
    director.hold(Focus::Battle, "key", 30_000.);
    assert_eq!(director.current(35_000.), &Focus::Follow);
}

fn pose(x: f32, distance_m: f32, yaw: f32) -> Pose {
    Pose {
        target: [x, 0.0, 0.0],
        distance_m,
        yaw,
        pitch: 0.5,
    }
}

#[test]
fn a_manual_move_holds_the_camera_until_the_resume_delay() {
    let mut director = Director::new(settings());
    assert_eq!(director.current(0.0), &Focus::Follow);
    director.manual(1000.0);
    assert_eq!(director.current(4999.0), &Focus::Free);
    assert_eq!(director.current(5000.0), &Focus::Follow);
    director.hold(Focus::Battle, "key", 6000.0);
    assert_eq!(director.current(9000.0), &Focus::Battle);
    assert_eq!(director.current(10000.0), &Focus::Follow);
}

#[test]
fn without_the_follow_a_manual_focus_stays() {
    let mut director = Director::new(FollowSettings {
        enabled: false,
        ..settings()
    });
    assert_eq!(director.current(0.0), &Focus::Free);
    director.hold(Focus::Combatant("wolf".to_owned()), "key", 0.0);
    assert_eq!(
        director.current(60_000.0),
        &Focus::Combatant("wolf".to_owned())
    );
    let mut on = settings();
    director.set_settings(on, 60_000.0);
    assert_eq!(director.current(60_000.0), &Focus::Follow);
    on.enabled = false;
    director.set_settings(on, 60_000.0);
    assert_eq!(director.current(60_000.0), &Focus::Free);
}

#[test]
fn the_glide_eases_to_the_pose_and_turns_the_short_way_round() {
    let mut director = Director::new(settings());
    let start = pose(0.0, 20.0, 3.0);
    let goal = pose(6.0, 4.5, -3.0);
    let mut now = start;
    let mut moves = Vec::new();
    for frame in 0..60 {
        let next = director
            .step(Some(goal), now, f64::from(frame) * 33.3, 0.)
            .expect("driving");
        moves.push((next.target[0] - now.target[0]).abs());
        now = next;
    }
    assert!((now.target[0] - 6.0).abs() < 0.05, "{now:?}");
    assert!((now.distance_m - 4.5).abs() < 0.05, "{now:?}");
    // From 3 rad to -3 rad the short way is up through pi (0.28 rad), not down through 0.
    let turned = now.yaw - start.yaw;
    assert!(
        (turned - (std::f32::consts::TAU - 6.0)).abs() < 0.05,
        "{turned}"
    );
    // It eases in and out: no step jumps, the first steps are small.
    let largest = moves.iter().copied().fold(0.0, f32::max);
    assert!(moves[1] < largest * 0.5, "{moves:?}");
    assert!(largest < 0.6, "no snap: {largest}");
    assert_eq!(director.step(None, now, 4000.0, 0.), None);
}

#[test]
fn an_arrival_is_settled_for_the_first_tile_even_with_a_long_glide() {
    use crate::follow::{Take, arrival_lift};
    for hz in [15, 30, 60, 120] {
        let mut director = Director::new(FollowSettings {
            glide_s: 1.3,
            ..settings()
        });
        let from = pose(-4., 5., 0.05);
        let to = pose(1., 19., 1.12);
        let mut now = from;
        for frame in 0..=3 * hz {
            let ms = f64::from(frame) * 1000. / f64::from(hz);
            let lift = arrival_lift(3000. - ms);
            let goal = Take::travel(from, to, lift);
            let previous = now;
            now = director.step(Some(goal), now, ms, lift).unwrap();
            assert!(now.distance_m >= previous.distance_m - 0.0001);
            assert!((now.yaw - previous.yaw).abs() * (hz as f32) < 2.5);
            if ms >= 2384. {
                assert!(
                    (now.distance_m - to.distance_m).abs() < 0.02,
                    "{hz} Hz at {ms}: {now:?}"
                );
            }
        }
    }
}

#[test]
fn a_new_turn_takes_the_camera_back_and_every_hand_over_is_noted() {
    let mut director = Director::new(settings());
    director.manual(1000.0);
    director.turn_started(2000.0);
    assert_eq!(director.current(2000.0), &Focus::Follow);
    director.hold(Focus::Battle, "key", 3000.0);
    assert_eq!(director.current(7000.0), &Focus::Follow);
    let changes: Vec<(String, &str, f64)> = director
        .take_changes()
        .into_iter()
        .map(|change| (change.focus.key().to_owned(), change.reason, change.at_ms))
        .collect();
    assert_eq!(
        changes,
        [
            ("free".to_owned(), "manual", 1000.0),
            ("follow".to_owned(), "turn_start", 2000.0),
            ("battle".to_owned(), "key", 3000.0),
            ("follow".to_owned(), "delay", 7000.0),
        ]
    );
    assert!(director.take_changes().is_empty());
    // With the follow off, a turn leaves the camera where it is.
    let mut off = Director::new(FollowSettings {
        enabled: false,
        ..settings()
    });
    off.turn_started(1000.0);
    assert_eq!(off.current(1000.0), &Focus::Free);
}

#[test]
fn an_initiative_change_does_not_cut_a_fall_in_midair_or_extend_its_insert() {
    let mut d = Director::new(settings());
    d.beat("down", 100., 1.8);
    assert!(d.filming_fall());
    d.turn_started(420.);
    d.turn_started(500.);
    assert_eq!(d.current(1460.), &Focus::Combatant("down".into()));
    assert!(d.filming_fall());
    assert_eq!(d.current(1471.), &Focus::Follow);
    assert!(!d.filming_fall());
    d.beat("other", 2000., 1.);
    d.turn_started(2800.);
    assert_eq!(d.current(3001.), &Focus::Follow);
}

#[test]
fn victory_replaces_a_death_beat_but_never_a_manual_focus() {
    let mut d = Director::new(settings());
    d.beat("fallen", 0., 1.8);
    d.finish_beat(300.);
    assert_eq!(d.focus(), &Focus::Follow);
    d.beat("fallen", 400., 1.8);
    d.hold(Focus::Combatant("fallen".into()), "key", 500.);
    assert!(!d.filming_fall());
    d.finish_beat(600.);
    assert_eq!(d.focus(), &Focus::Combatant("fallen".into()));
}

#[test]
fn a_manual_selection_of_the_intro_subject_leaves_card_framing() {
    let mut d = Director::new(settings());
    d.hold(Focus::Combatant("hero".into()), "intro", 0.);
    assert!(d.introducing());
    d.hold(Focus::Combatant("hero".into()), "key", 100.);
    assert!(!d.introducing());
}

#[test]
fn battlefield_view_locks_wide_overview_across_turns_and_returns_to_cinematic_when_unlocked() {
    let mut d = Director::new(settings());
    assert!(!d.is_battlefield_view());
    d.set_battlefield_view(true, 1000.0);
    assert!(d.is_battlefield_view());
    assert_eq!(d.current(1000.0), &Focus::Battle);
    // Turning over to the next combatant keeps the locked wide battlefield overview.
    d.turn_started(2000.0);
    assert_eq!(d.current(2000.0), &Focus::Battle);
    // Death beats never hijack the locked battlefield overview.
    d.beat("fallen", 2500.0, 1.8);
    assert_eq!(d.current(2600.0), &Focus::Battle);
    // Manual orbit yields back to the wide battlefield overview after the resume delay.
    d.manual(3000.0);
    assert_eq!(d.current(4000.0), &Focus::Free);
    assert_eq!(d.current(7000.0), &Focus::Battle);
    // Switching back to Cinematic restores Follow.
    d.set_battlefield_view(false, 8000.0);
    assert!(!d.is_battlefield_view());
    assert_eq!(d.current(8000.0), &Focus::Follow);
}
