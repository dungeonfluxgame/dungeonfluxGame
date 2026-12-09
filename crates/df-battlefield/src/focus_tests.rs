use crate::focus::{Band, FigureBox, band_of, blur_weight, strength};

const ASPECT: f32 = 16.0 / 9.0;
/// The church scene's tilt-shift: a band 0.22 high, feathered over 0.15.
const LEAST_HALF: f32 = 0.11;
const FEATHER: f32 = 0.15;

/// The box of a figure standing from `feet` to `head` on the screen, a third of its height wide.
fn figure(feet: [f32; 2], head: [f32; 2]) -> Option<FigureBox> {
    let side = (feet[1] - head[1]).abs() * 0.3 / ASPECT;
    FigureBox::around(
        &[
            [feet[0] - side, feet[1]],
            [feet[0] + side, feet[1]],
            [head[0] - side, head[1]],
            [head[0] + side, head[1]],
        ],
        ASPECT,
    )
}

#[test]
fn every_figure_in_view_is_sharp_and_the_room_past_them_softens() {
    // A wide shot: figures from near the top of the screen to near its bottom, and a close one.
    let figures = [
        ([0.2, 0.3], [0.2, 0.24]),
        ([0.8, 0.45], [0.8, 0.35]),
        ([0.5, 0.92], [0.5, 0.62]),
        ([0.05, 0.6], [0.06, 0.5]),
    ];
    let boxes: Vec<FigureBox> = figures
        .iter()
        .filter_map(|(feet, head)| figure(*feet, *head))
        .collect();
    assert_eq!(boxes.len(), figures.len());
    let band = band_of(&boxes, LEAST_HALF).expect("a band");
    for (feet, head) in figures {
        for along in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let point = [
                head[0] + (feet[0] - head[0]) * along,
                head[1] + (feet[1] - head[1]) * along,
            ];
            let weight = blur_weight(point, band, (FEATHER, 0.0), ASPECT, &boxes);
            assert_eq!(weight, 0.0, "figure at {point:?} is soft ({band:?})");
        }
    }
    // Even with the band somewhere else (easing between subjects), the figures stay sharp.
    let elsewhere = Band {
        centre: 0.1,
        half: 0.05,
    };
    for (feet, head) in figures {
        let middle = [(feet[0] + head[0]) * 0.5, (feet[1] + head[1]) * 0.5];
        assert_eq!(
            blur_weight(middle, elsewhere, (FEATHER, 0.0), ASPECT, &boxes),
            0.0
        );
    }
    // A close shot of one figure: the floor far behind it (the top) and the ground at the
    // bottom edge soften fully.
    let close = [figure([0.5, 0.7], [0.5, 0.3]).expect("in view")];
    let band = band_of(&close, LEAST_HALF).expect("a band");
    assert_eq!(
        blur_weight([0.5, 0.02], band, (FEATHER, 0.0), ASPECT, &close),
        1.0
    );
    assert!(blur_weight([0.1, 0.99], band, (FEATHER, 0.0), ASPECT, &close) > 0.6);
}

#[test]
fn a_figure_off_the_screen_has_no_box_and_the_shot_sets_the_strength() {
    assert_eq!(figure([1.4, 0.5], [1.4, 0.3]), None);
    assert_eq!(FigureBox::around(&[], ASPECT), None);
    assert_eq!(band_of(&[], LEAST_HALF), None);
    assert_eq!(strength(1.3, true), 0.0, "straight down: off");
    assert_eq!(strength(0.9, true), 1.0, "wide: the full miniature");
    let close = strength(0.5, false);
    assert!(close > 0.0 && close < 0.6, "close: lighter, {close}");
}
