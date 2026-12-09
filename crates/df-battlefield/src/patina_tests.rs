use crate::focus::{FIGURE_FEATHER, FigureBox, clear_of_figures};
use crate::follow::Pose;
use crate::patina::{GRAIN_FPS, Parallax, PatinaFrame, shaft_source, uniform};
use crate::wire::PatinaSettings;

fn pose(yaw: f32) -> Pose {
    Pose {
        target: [0.0, 0.0, 0.0],
        distance_m: 10.0,
        yaw,
        pitch: 0.6,
    }
}

fn frame(time_s: f32, paused: f32) -> PatinaFrame {
    PatinaFrame {
        time_s,
        pose: pose(0.0),
        parallax: [0.0, 0.0],
        paused,
    }
}

/// The scene's patina from its manifest (`resources.battle.post.patina`).
fn scene_patina(manifest: &str) -> PatinaSettings {
    let value: serde_json::Value = serde_json::from_str(manifest).expect("a manifest");
    serde_json::from_value(value["resources"]["battle"]["post"]["patina"].clone())
        .expect("a patina")
}

#[test]
fn the_bright_church_has_sunlit_dust_and_shafts_and_the_dim_barn_grain_and_a_deeper_edge() {
    let church = scene_patina(include_str!("../../../assets/battle/scenes/church.json"));
    let barn = scene_patina(include_str!("../../../assets/battle/scenes/barn.json"));
    assert!(church.enabled && barn.enabled);
    assert!(church.dust > barn.dust, "{church:?} {barn:?}");
    assert!(
        church.rays > 0.0 && barn.rays == 0.0,
        "the barn has no sun to cast shafts"
    );
    assert!(barn.grain > church.grain && barn.vignette > church.vignette);
    // The edge is warm: red over blue.
    for scene in [church, barn] {
        assert!(scene.edge_tint[0] > scene.edge_tint[2]);
        assert!(scene.grain <= 0.08, "grain stays fine: {}", scene.grain);
    }
}

#[test]
fn a_patina_switched_off_draws_nothing_and_a_pause_deepens_its_edge() {
    let settings = PatinaSettings::default();
    let off = uniform(
        &PatinaSettings {
            enabled: false,
            ..settings
        },
        &frame(3.0, 1.0),
    );
    assert_eq!(off[0], [0.0; 4], "no dust, shafts, grain or falloff");
    assert_eq!(off[2][3], 0.0, "and no deeper falloff in a pause");
    let playing = uniform(&settings, &frame(3.0, 0.0));
    let paused = uniform(&settings, &frame(3.0, 1.0));
    assert_eq!(playing[2][3], 0.0);
    assert_eq!(paused[2][3], settings.pause_vignette);
    assert_eq!(playing[1][3], settings.dust_px);
}

#[test]
fn the_grain_changes_twenty_four_times_a_second_and_its_frames_wrap() {
    let settings = PatinaSettings::default();
    let grain_frame = |time_s: f32| uniform(&settings, &frame(time_s, 0.0))[3][3];
    assert_eq!(grain_frame(0.0), 0.0);
    assert_eq!(grain_frame(0.5 / GRAIN_FPS), 0.0, "held through its frame");
    assert_eq!(grain_frame(1.5 / GRAIN_FPS), 1.0);
    assert_eq!(grain_frame(1.0), GRAIN_FPS);
    // After an hour the frame number is still small enough for the shader's noise.
    assert!(grain_frame(3600.0) < 4096.0);
}

#[test]
fn the_shafts_come_from_the_sun_s_side_strongest_looking_toward_it() {
    // Sun from +X; the camera at yaw 0 looks toward -Z, so +X is to its right.
    let sun = [1.0, 1.0, 0.0];
    let (anchor, side_on) = shaft_source(sun, &pose(0.0));
    assert!(
        anchor[0] > 0.9 && anchor[1] < 0.0,
        "{anchor:?}: right of the screen, above it"
    );
    // At yaw -π/2 the eye stands at -X, looking toward +X: into the sun.
    let (toward_anchor, facing) = shaft_source(sun, &pose(-std::f32::consts::FRAC_PI_2));
    assert!((toward_anchor[0] - 0.5).abs() < 0.01, "{toward_anchor:?}");
    let (_, away) = shaft_source(sun, &pose(std::f32::consts::FRAC_PI_2));
    assert!(
        facing > side_on && side_on > away,
        "{facing} {side_on} {away}"
    );
    assert!(away > 0.0);
    assert_eq!(
        shaft_source([1.0, -0.2, 0.0], &pose(0.0)).1,
        0.0,
        "no sun under the floor"
    );
}

#[test]
fn the_motes_slide_with_the_camera_and_do_not_jump_when_its_turn_wraps() {
    let mut parallax = Parallax::default();
    assert_eq!(parallax.step(pose(3.1)), [0.0, 0.0]);
    let wrapped = parallax.step(pose(-3.1));
    assert!(wrapped[0] > 0.0 && wrapped[0] < 0.1, "{wrapped:?}");
    let mut panned = Parallax::default();
    panned.step(pose(0.0));
    let moved = panned.step(Pose {
        target: [1.0, 0.0, 0.0],
        ..pose(0.0)
    });
    assert!(moved[0] > 0.0 && moved[1] == 0.0, "{moved:?}");
}

#[test]
fn the_motes_shafts_and_grain_keep_off_every_figure() {
    let boxes = [FigureBox {
        min: [0.4, 0.3],
        max: [0.5, 0.7],
    }];
    assert_eq!(clear_of_figures([0.45, 0.5], 16.0 / 9.0, &boxes), 0.0);
    let half_out = clear_of_figures([0.45, 0.7 + FIGURE_FEATHER * 0.5], 16.0 / 9.0, &boxes);
    assert!((half_out - 0.5).abs() < 0.01, "{half_out}");
    assert_eq!(clear_of_figures([0.9, 0.5], 16.0 / 9.0, &boxes), 1.0);
    assert_eq!(clear_of_figures([0.45, 0.5], 16.0 / 9.0, &[]), 1.0);
}
