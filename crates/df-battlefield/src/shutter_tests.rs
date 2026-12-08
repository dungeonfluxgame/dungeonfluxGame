use crate::shutter::{PRESETS, ShutterSettings, preset};

#[test]
fn a_shutter_open_half_the_frame_blurs_half_its_motion() {
    let film = ShutterSettings::default();
    assert_eq!(film.angle_deg, 180.0);
    assert_eq!(film.exposure_share(None, 16.7), 0.5);
    let crisp = preset("crisp").expect("a preset");
    assert_eq!(crisp.exposure_share(None, 16.7), 0.25);
    let dreamy = preset("dreamy").expect("a preset");
    assert_eq!(dreamy.exposure_share(None, 16.7), 0.75);
}

#[test]
fn a_late_frame_is_scaled_back_to_one_paced_frame() {
    let film = ShutterSettings::default();
    let interval = 1000.0 / 24.0;
    let on_time = film.exposure_share(Some(interval), interval);
    assert!((on_time - 0.5).abs() < 1e-6, "{on_time}");
    let late = film.exposure_share(Some(interval), interval * 2.0);
    assert!(
        (late - 0.25).abs() < 1e-6,
        "twice the time is twice the motion: {late}"
    );
    let early = film.exposure_share(Some(interval), interval * 0.5);
    assert!(
        (early - 0.5).abs() < 1e-6,
        "an early frame never blurs more: {early}"
    );
}

#[test]
fn off_and_a_closed_shutter_blur_nothing() {
    let off = preset("off").expect("a preset");
    assert_eq!(off.exposure_share(None, 16.7), 0.0);
    assert!(!off.active());
    let closed = ShutterSettings {
        angle_deg: 0.0,
        ..ShutterSettings::default()
    };
    assert_eq!(closed.exposure_share(None, 16.7), 0.0);
    assert!(!closed.active());
    let shown = ShutterSettings {
        show_velocity: true,
        ..off
    };
    assert!(shown.active(), "the velocity view runs the pass");
}

#[test]
fn every_preset_is_named() {
    for (key, _) in PRESETS {
        assert!(preset(key).is_some(), "{key}");
    }
    assert_eq!(preset("vhs"), None);
}
