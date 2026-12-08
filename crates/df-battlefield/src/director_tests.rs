use crate::director::{Director, Focus};
use crate::follow::Framing;
use crate::wire::FollowSettings;

fn settings() -> FollowSettings {
    FollowSettings {
        enabled: true,
        glide_s: 0.8,
        resume_s: 4.0,
        margin_m: 2.0,
    }
}

fn goal(x: f32, radius_m: f32) -> Option<Framing> {
    Some(Framing {
        centre: [x, 0.0, 0.0],
        radius_m,
    })
}

#[test]
fn a_manual_move_holds_the_camera_until_the_resume_delay() {
    let mut director = Director::new(settings(), 10.0);
    assert_eq!(director.current(0.0), &Focus::Follow);
    director.manual(1000.0);
    assert_eq!(director.current(4999.0), &Focus::Free);
    assert_eq!(director.current(5000.0), &Focus::Follow);
    director.hold(Focus::Battle, 6000.0);
    assert_eq!(director.current(9000.0), &Focus::Battle);
    assert_eq!(director.current(10000.0), &Focus::Follow);
}

#[test]
fn without_the_follow_a_manual_focus_stays() {
    let mut director = Director::new(
        FollowSettings {
            enabled: false,
            ..settings()
        },
        10.0,
    );
    assert_eq!(director.current(0.0), &Focus::Free);
    director.hold(Focus::Combatant("wolf".to_owned()), 0.0);
    assert_eq!(
        director.current(60_000.0),
        &Focus::Combatant("wolf".to_owned())
    );
    let mut on = settings();
    director.set_settings(on);
    assert_eq!(director.current(60_000.0), &Focus::Follow);
    on.enabled = false;
    director.set_settings(on);
    assert_eq!(director.current(60_000.0), &Focus::Free);
}

#[test]
fn the_glide_keeps_the_users_zoom_unless_the_pair_needs_more() {
    let fit = |radius: f32| radius * 2.0;
    let mut director = Director::new(settings(), 10.0);
    let mut last = None;
    for frame in 0..60 {
        last = director.step(goal(6.0, 2.0), [0.0; 3], 10.0, fit, f64::from(frame) * 33.3);
    }
    let (target, distance) = last.expect("driving");
    assert!((target[0] - 6.0).abs() < 0.05, "{target:?}");
    assert!((distance - 10.0).abs() < 0.05, "kept the zoom: {distance}");
    for frame in 60..120 {
        last = director.step(
            goal(6.0, 8.0),
            target,
            distance,
            fit,
            f64::from(frame) * 33.3,
        );
    }
    let (_, distance) = last.expect("driving");
    assert!(
        (distance - 16.0).abs() < 0.1,
        "zoomed out to fit: {distance}"
    );
    assert_eq!(director.step(None, target, distance, fit, 4000.0), None);
}
