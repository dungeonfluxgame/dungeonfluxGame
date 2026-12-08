use crate::figures::{Figure, Pose, add_figure, height_m};
use crate::wire::{CreatureSize, Side};

fn figure(size: CreatureSize, pose: Pose) -> Figure {
    Figure {
        base: [10.0, 2.0, -4.0],
        heading: 0.7,
        size,
        side: Side::Heroes,
        active: false,
        pose,
        body: true,
    }
}

/// The highest point and the widest reach from the base's middle of a figure's triangles.
fn extent(figure: &Figure) -> (f32, f32) {
    let mut triangles = Vec::new();
    add_figure(&mut triangles, figure, 1.524);
    assert!(!triangles.is_empty() && triangles.len() % 3 == 0);
    triangles
        .iter()
        .fold((f32::MIN, 0.0_f32), |(top, reach), vertex| {
            let away = (vertex[0] - figure.base[0]).hypot(vertex[2] - figure.base[2]);
            (top.max(vertex[1] - figure.base[1]), reach.max(away))
        })
}

#[test]
fn a_standing_figure_is_as_tall_as_its_size_and_its_base_covers_its_space() {
    for size in [
        CreatureSize::Small,
        CreatureSize::Medium,
        CreatureSize::Large,
    ] {
        let (top, _) = extent(&figure(size, Pose::Standing));
        let expected = height_m(size) + 0.07;
        assert!(
            (top - expected).abs() < 0.05,
            "{size:?}: {top} vs {expected}"
        );
    }
    let (_, huge_reach) = extent(&figure(CreatureSize::Huge, Pose::Standing));
    assert!(
        huge_reach > 1.524 * 1.2 && huge_reach < 1.524 * 1.5,
        "a Huge base spans most of 3x3 squares: {huge_reach}"
    );
}

#[test]
fn fallen_figures_lie_low() {
    for pose in [Pose::Prone, Pose::Down, Pose::Dead] {
        let (top, _) = extent(&figure(CreatureSize::Medium, pose));
        assert!(top < 0.8, "{pose:?} lies down: {top}");
    }
}

#[test]
fn a_figure_with_a_picture_keeps_only_its_base_and_ring() {
    let with_body = figure(CreatureSize::Medium, Pose::Standing);
    let base_only = Figure {
        body: false,
        ..with_body
    };
    let (mut full, mut bare) = (Vec::new(), Vec::new());
    add_figure(&mut full, &with_body, 1.524);
    add_figure(&mut bare, &base_only, 1.524);
    assert!(!bare.is_empty() && bare.len() < full.len());
    let highest = bare.iter().map(|vertex| vertex[1]).fold(f32::MIN, f32::max);
    assert!(
        highest - with_body.base[1] < 0.1,
        "only the base: {highest}"
    );
    // The motion blur builds each figure twice, now and on the last frame: the same flags give
    // the same count wherever it stands.
    let mut moved = Vec::new();
    add_figure(
        &mut moved,
        &Figure {
            base: [0.0, 0.0, 0.0],
            heading: -2.0,
            ..base_only
        },
        1.524,
    );
    assert_eq!(moved.len(), bare.len());
}
