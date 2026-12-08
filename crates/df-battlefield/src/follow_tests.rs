use crate::follow::{Spring, fit_distance, framing};

#[test]
fn a_spring_glides_to_its_goal_in_about_the_glide_time_without_overshoot() {
    let mut spring = Spring::at(0.0);
    let mut previous = 0.0;
    let mut steps = Vec::new();
    // 30 frames a second for a second, with a 0.8 s glide.
    for _ in 0..30 {
        let value = spring.step(10.0, 0.8, 1.0 / 30.0);
        assert!(value <= 10.0 + 1e-4, "no overshoot: {value}");
        assert!(value >= previous, "monotonic: {value} after {previous}");
        steps.push(value - previous);
        previous = value;
    }
    assert!(steps[0] < steps[4], "it eases out of rest: {steps:?}");
    let at_glide = {
        let mut spring = Spring::at(0.0);
        (0..24).map(|_| spring.step(10.0, 0.8, 1.0 / 30.0)).last()
    };
    assert!(at_glide.is_some_and(|value| value > 9.5), "{at_glide:?}");
}

#[test]
fn a_spring_tracks_a_moving_goal_smoothly() {
    let mut spring = Spring::at(0.0);
    let mut speeds = Vec::new();
    let mut previous = 0.0;
    for frame in 1..=90 {
        // The goal walks 0.15 m a frame.
        let goal = frame as f32 * 0.15;
        let value = spring.step(goal, 0.8, 1.0 / 30.0);
        speeds.push(value - previous);
        previous = value;
    }
    let late = &speeds[60..];
    let (low, high) = late
        .iter()
        .fold((f32::MAX, f32::MIN), |(low, high), speed| {
            (low.min(*speed), high.max(*speed))
        });
    assert!(high - low < 1e-3, "steady tracking speed: {low}..{high}");
}

#[test]
fn a_framing_holds_its_points_and_fits_the_view() {
    let frame = framing(&[[0.0, 0.0, 0.0], [4.0, 0.0, 0.0]], 1.0).expect("two points");
    assert_eq!(frame.centre, [2.0, 0.0, 0.0]);
    assert!((frame.radius_m - 3.0).abs() < 1e-5);
    assert_eq!(framing(&[], 1.0), None);
    let wide = fit_distance(3.0, 0.9, 2.0);
    let tall = fit_distance(3.0, 0.9, 0.5);
    assert!((wide - 3.0 / 0.45_f32.sin()).abs() < 1e-3, "{wide}");
    assert!(tall > wide, "a narrow view must stand further back");
}

#[test]
fn a_spring_tracks_a_moving_goal_evenly_at_uneven_frame_gaps() {
    // A 24 fps lock on a 60 Hz screen draws frames two and three refreshes apart; the motion
    // blur smears whatever the camera does each frame, so its speed must not wobble with them.
    let mut spring = Spring::at(0.0);
    let (mut now_s, mut previous) = (0.0_f32, 0.0_f32);
    let mut speeds = Vec::new();
    for frame in 0..120 {
        let gap_s = if frame % 2 == 0 {
            2.0 / 60.0
        } else {
            3.0 / 60.0
        };
        now_s += gap_s;
        // The goal walks 3 m a second.
        let value = spring.step(now_s * 3.0, 0.8, gap_s);
        speeds.push((value - previous) / gap_s);
        previous = value;
    }
    let late = &speeds[80..];
    let (low, high) = late
        .iter()
        .fold((f32::MAX, f32::MIN), |(low, high), speed| {
            (low.min(*speed), high.max(*speed))
        });
    assert!(high - low < 0.03, "even metres a second: {late:?}");
}
