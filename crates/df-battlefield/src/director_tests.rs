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
            .step(Some(goal), now, f64::from(frame) * 33.3)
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
    assert_eq!(director.step(None, now, 4000.0), None);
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
