use crate::figures::{Figure, Pose, add_figure, height_m, heights};
use crate::wire::{CreatureSize, Side};

fn figure(size: CreatureSize, pose: Pose) -> Figure {
    Figure {
        base: [10.0, 2.0, -4.0],
        heading: 0.7,
        size,
        side: Side::Heroes,
        pose,
        body: true,
    }
}

/// The highest point and the widest reach from the base's middle of a figure's triangles.
fn extent(figure: &Figure) -> (f32, f32) {
    let mut triangles = Vec::new();
    add_figure(&mut triangles, figure);
    assert!(!triangles.is_empty() && triangles.len() % 3 == 0);
    triangles
        .iter()
        .fold((f32::MIN, 0.0_f32), |(top, reach), vertex| {
            let away = (vertex[0] - figure.base[0]).hypot(vertex[2] - figure.base[2]);
            (top.max(vertex[1] - figure.base[1]), reach.max(away))
        })
}

#[test]
fn a_standing_figure_is_as_tall_as_its_size_and_stands_inside_its_space() {
    for size in [
        CreatureSize::Small,
        CreatureSize::Medium,
        CreatureSize::Large,
        CreatureSize::Huge,
    ] {
        let (top, reach) = extent(&figure(size, Pose::Standing));
        let expected = height_m(size) + crate::sprites::FEET_LIFT_M;
        assert!(
            (top - expected).abs() < 0.05,
            "{size:?}: {top} vs {expected}"
        );
        let half_space = f32::from(size.squares()) * 1.524 * 0.5;
        assert!(reach < half_space, "{size:?}: {reach} vs {half_space}");
    }
}

#[test]
fn fallen_figures_lie_low() {
    for pose in [Pose::Prone, Pose::Down, Pose::Dead] {
        let (top, _) = extent(&figure(CreatureSize::Medium, pose));
        assert!(top < 0.8, "{pose:?} lies down: {top}");
    }
}

#[test]
fn a_figure_with_a_picture_draws_no_disc_or_body_here() {
    let pictured = Figure {
        body: false,
        ..figure(CreatureSize::Medium, Pose::Dead)
    };
    let mut triangles = Vec::new();
    add_figure(&mut triangles, &pictured);
    assert!(triangles.is_empty(), "its ground is its smoke (`bases`)");
}

/// Where `point` shows on a 1920 by 1080 screen for an eye at `eye` looking along +X with a
/// 40 degree vertical field of view: a pinhole camera, enough to compare two points' heights.
fn screen_y(eye: [f32; 3], point: [f32; 3]) -> f32 {
    let ahead = point[0] - eye[0];
    let up = point[1] - eye[1];
    let focal_px = 540.0 / (20.0_f32).to_radians().tan();
    540.0 - up / ahead * focal_px
}

#[test]
fn a_model_taller_than_its_size_keeps_its_plate_over_its_own_crown() {
    use crate::figures::{label_over_head, label_over_top, modelled_label};
    let eye = [0.0, 1.2, 0.0];
    let base = [8.0, 0.0, 0.0];
    let by_size = label_over_top(base, CreatureSize::Medium, Pose::Standing);
    // A hooded captain a quarter metre taller than a medium figure: its plate stays over its
    // crown, at least 4 px over it on the screen.
    let crown = [8.0, height_m(CreatureSize::Medium) + 0.25, 0.0];
    let head = [8.0, crown[1] - 0.47, 0.0];
    let plate = modelled_label(label_over_head(head, crown[1] - head[1]), by_size);
    assert!(
        screen_y(eye, crown) - screen_y(eye, plate) >= 4.0,
        "{plate:?} sits on the crown {crown:?}"
    );
    // A crown read a metre too high does not float the plate.
    let misread = label_over_head(head, 1.5);
    let plate = modelled_label(misread, by_size);
    assert!(
        plate[1] < misread[1] && plate[1] <= by_size[1] + 0.4,
        "{plate:?}"
    );
}

#[test]
fn a_name_plate_points_just_over_its_own_head_not_metres_above_it() {
    use crate::figures::{label_over_head, label_over_top};
    // A side view from 8 m away at chest height, as the evaluator's camera saw Kaelen.
    let eye = [0.0, 1.2, 0.0];
    let base = [8.0, 0.0, 0.0];
    // A model's head bone sits at the base of the skull, about 1.33 m up on a 1.8 m figure.
    let head = [8.0, 1.33, 0.0];
    let crown = [8.0, 1.8, 0.0];
    let plate = label_over_head(head, crown[1] - head[1]);
    let gap_px = screen_y(eye, crown) - screen_y(eye, plate);
    assert!(
        (0.0..=40.0).contains(&gap_px),
        "the plate points {gap_px:.0} px over the crown"
    );
    // A sprite's plate points just over its picture's top.
    let top = [8.0, height_m(CreatureSize::Medium), 0.0];
    let plate = label_over_top(base, CreatureSize::Medium, Pose::Standing);
    let gap_px = screen_y(eye, top) - screen_y(eye, plate);
    assert!(
        (0.0..=40.0).contains(&gap_px),
        "the plate points {gap_px:.0} px over the sprite (the old 1.25 m lift was about 230 px)"
    );
}

#[test]
fn every_species_stands_inside_its_rules_range_and_sizes_rise() {
    let heights = heights();
    let metres_per_foot = 0.3048;
    for (species, sizes) in &heights.species {
        for (size, entry) in sizes {
            let size = CreatureSize::ALL
                .into_iter()
                .find(|known| known.key() == size)
                .unwrap_or_else(|| panic!("{species}: unknown size {size}"));
            let [low, high] = entry.range_ft.map(|feet| feet * metres_per_foot);
            assert!(
                (low..=high).contains(&entry.height_m),
                "{species} {size:?}: {} m outside {low}-{high} m",
                entry.height_m
            );
            assert_eq!(heights.species_m(species, size), Some(entry.height_m));
        }
    }
    let by_size = CreatureSize::ALL.map(height_m);
    assert!(
        by_size.windows(2).all(|pair| pair[0] < pair[1]),
        "{by_size:?}"
    );
    // A picture or stand-in of a size is as tall as a human of that size, so a human hero drawn
    // as a picture matches one drawn as a model.
    for size in [CreatureSize::Small, CreatureSize::Medium] {
        assert_eq!(heights.species_m("human", size), Some(height_m(size)));
    }
    // A Large ogre about 2.7-3 m, a Small creature about 1 m.
    assert!((2.7..=3.0).contains(&height_m(CreatureSize::Large)));
    assert!((0.9..=1.2).contains(&height_m(CreatureSize::Small)));
}
