use crate::aa::{
    AA_RECIPE, AaMode, LAYER_CLEAR, LAYER_COLOUR, LAYER_DEPTH, LAYER_RESOLVED, LayerKind,
    MOST_WIDENING, MSAA_SAMPLES, NORMAL_SPREAD, RECT_MARGIN_PX, highlight_power, highlight_scale,
    over, resolve, screen_rect, widened_alpha2,
};

const MODEL_SHADER: &str = include_str!("model.wgsl");

#[test]
fn each_mode_key_is_its_serde_name() {
    for mode in AaMode::ALL {
        let serde = serde_json::to_string(&mode).expect("a mode serialises");
        assert_eq!(serde, format!("\"{}\"", mode.key()));
        assert_eq!(AaMode::from_key(mode.key()), Some(mode));
    }
    assert_eq!(AaMode::from_key("fxaa"), None);
    assert_eq!(AaMode::default(), AaMode::Multisample);
    assert!(AaMode::Multisample.widens_highlights());
    assert!(!AaMode::Off.widens_highlights());
}

#[test]
fn the_mode_is_logged_as_feel_aa() {
    let entry = AaMode::Multisample.log_entry(1250.0);
    assert_eq!(entry.recipe, AA_RECIPE);
    assert_eq!(AA_RECIPE, "feel:aa");
    assert_eq!(entry.part, "multisample");
    assert_eq!(entry.at_ms, 1250.0);
    assert_eq!(AaMode::Off.log_entry(0.0).part, "off");
}

#[test]
fn the_layer_pass_targets_share_four_samples_and_resolve_to_one_read_picture() {
    // A pass's attachments must agree on their sample count, and WebGPU guarantees only 1 and 4.
    assert_eq!(MSAA_SAMPLES, 4);
    assert_eq!(LAYER_COLOUR.samples, MSAA_SAMPLES);
    assert_eq!(LAYER_DEPTH.samples, LAYER_COLOUR.samples);
    assert_eq!(LAYER_COLOUR.kind, LayerKind::Colour);
    assert_eq!(LAYER_DEPTH.kind, LayerKind::Depth);
    // A resolve target has one sample and the multisampled colour's format; the composite reads it.
    assert_eq!(LAYER_RESOLVED.samples, 1);
    assert_eq!(LAYER_RESOLVED.kind, LAYER_COLOUR.kind);
    // Only the resolved picture is read: the multisampled ones are resolved, then discarded.
    let read = [LAYER_COLOUR, LAYER_DEPTH, LAYER_RESOLVED].map(|target| target.sampled);
    assert_eq!(read, [false, false, true]);
    assert_eq!(LAYER_CLEAR[3], 0.0, "an uncovered sample is transparent");
}

#[test]
fn a_half_covered_pixel_mixes_figure_and_scene_without_a_dark_fringe() {
    let figure = [0.8, 0.2, 0.1, 1.0];
    let scene = [0.1, 0.3, 0.9, 1.0];
    let half = resolve(&[figure, figure, LAYER_CLEAR, LAYER_CLEAR]);
    assert_eq!(half, [0.4, 0.1, 0.05, 0.5]);
    let shown = over(half, scene);
    for channel in 0..3 {
        let mixed = 0.5 * figure[channel] + 0.5 * scene[channel];
        assert!((shown[channel] - mixed).abs() < 1e-6, "{shown:?}");
    }
    assert_eq!(over(resolve(&[LAYER_CLEAR; 4]), scene), scene);
    assert_eq!(over(resolve(&[figure; 4]), scene), figure);
}

#[test]
fn a_pixel_shared_by_two_figures_shows_each_by_its_samples() {
    let near = [1.0, 0.0, 0.0, 1.0];
    let far = [0.0, 1.0, 0.0, 1.0];
    let scene = [0.0, 0.0, 1.0, 1.0];
    let shown = over(resolve(&[near, near, near, far]), scene);
    assert_eq!(
        shown,
        [0.75, 0.25, 0.0, 1.0],
        "fully covered, the scene is hidden"
    );
}

/// A column-major projection whose clip w is the distance in front of an eye looking down -z.
fn looking_down_minus_z() -> [f32; 16] {
    let mut matrix = [0.0; 16];
    matrix[0] = 1.0;
    matrix[5] = 1.0;
    matrix[10] = 1.0;
    matrix[11] = -1.0;
    matrix
}

#[test]
fn the_composite_rectangle_holds_each_figure_with_a_margin() {
    let identity = std::array::from_fn(|index| if index % 5 == 0 { 1.0 } else { 0.0 });
    let rect = screen_rect(&identity, [([0.0, 0.0, 0.0], 0.5)], [100, 100]).expect("on screen");
    let from = (25.0 - RECT_MARGIN_PX) as u32;
    let width = (50.0 + 2.0 * RECT_MARGIN_PX) as u32;
    assert_eq!(rect, [from, from, width, width]);
    // Two figures: one rectangle round both, y down the screen.
    let pair = [([-0.5, 0.5, 0.0], 0.25), ([0.5, -0.5, 0.0], 0.25)];
    let rect = screen_rect(&identity, pair, [200, 100]).expect("on screen");
    assert_eq!(rect, [23, 10, 154, 80]);
}

#[test]
fn the_composite_rectangle_is_clamped_dropped_off_screen_and_whole_behind_the_eye() {
    let identity = std::array::from_fn(|index| if index % 5 == 0 { 1.0 } else { 0.0 });
    let edge = screen_rect(&identity, [([1.0, 0.0, 0.0], 0.5)], [100, 100]).expect("half on");
    assert_eq!(
        edge[0] + edge[2],
        100,
        "clamped to the right edge: {edge:?}"
    );
    assert_eq!(
        screen_rect(&identity, [([5.0, 0.0, 0.0], 0.5)], [100, 100]),
        None
    );
    assert_eq!(screen_rect(&identity, [], [100, 100]), None);
    let view = looking_down_minus_z();
    assert!(screen_rect(&view, [([0.0, 0.0, -5.0], 1.0)], [100, 100]).is_some());
    assert_eq!(
        screen_rect(
            &view,
            [([0.0, 0.0, -5.0], 1.0), ([0.0, 0.0, 0.0], 1.0)],
            [640, 360]
        ),
        Some([0, 0, 640, 360]),
        "a figure reaching behind the eye could be anywhere on the screen",
    );
}

#[test]
fn off_axis_and_rear_casters_do_not_expand_the_visible_layer() {
    let view = looking_down_minus_z();
    let size = [1280, 720];
    let front = ([0., 0., -8.], 1.);
    for missed in [
        ([0., 0., 6.], 1.),
        ([5., 0., 0.2], 1.),
        ([0., -6., -0.2], 1.),
        ([6.8, 0., -5.], 1.),
    ] {
        assert_eq!(screen_rect(&view, [missed], size), None);
        assert_eq!(
            screen_rect(&view, [missed, front], size),
            screen_rect(&view, [front], size)
        );
    }
    // Centre is offscreen, but the near tangent and resolve fringe are visible.
    assert!(screen_rect(&view, [([6.41, 0., -5.], 1.)], size).is_some());
    assert!(screen_rect(&view, [([5.01, 0., -5.], 0.001)], size).is_some());
}

#[test]
fn a_flat_surface_keeps_its_highlight_and_a_turning_one_widens_it_within_bounds() {
    let glossy = 0.25_f32.powi(4);
    assert_eq!(widened_alpha2(glossy, 0.0), glossy);
    let gentle = widened_alpha2(glossy, 0.01);
    let sharp = widened_alpha2(glossy, 0.2);
    assert!(
        glossy < gentle && gentle < sharp,
        "{glossy} {gentle} {sharp}"
    );
    assert!((gentle - (glossy + 2.0 * NORMAL_SPREAD * 0.01)).abs() < 1e-7);
    assert_eq!(widened_alpha2(glossy, 100.0), glossy + MOST_WIDENING);
    assert_eq!(widened_alpha2(0.95, 100.0), 1.0);
    assert_eq!(
        widened_alpha2(glossy, -1.0),
        glossy,
        "a change is never negative"
    );
}

#[test]
fn a_widened_highlight_is_wider_and_dimmer_at_its_peak() {
    let glossy = 0.25_f32.powi(4);
    let widened = widened_alpha2(glossy, 0.1);
    assert!(highlight_power(widened) < highlight_power(glossy));
    assert_eq!(highlight_scale(glossy, glossy), 1.0);
    let scale = highlight_scale(glossy, widened);
    assert!(scale > 0.0 && scale < 1.0, "{scale}");
    // An unnormalised lobe of power n reflects about its peak over n plus two: the same in all.
    let reflected = |alpha2: f32, peak: f32| peak / (highlight_power(alpha2) + 2.0);
    let ratio = reflected(widened, scale) / reflected(glossy, 1.0);
    assert!((ratio - 1.0).abs() < 1e-5, "{ratio}");
}

#[test]
fn the_shader_widens_highlights_with_the_same_constants() {
    for (name, value) in [
        ("NORMAL_SPREAD", NORMAL_SPREAD),
        ("MOST_WIDENING", MOST_WIDENING),
    ] {
        let line = format!("const {name}: f32 = {value:?};");
        assert!(MODEL_SHADER.contains(&line), "model.wgsl lacks `{line}`");
    }
}
