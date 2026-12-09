use crate::bases::{
    ACTING_EASE_MS, ASH_TINT, BaseInstance, BaseLooks, DRAIN_MS, FALLEN_OPACITY, FOE_TINT,
    FigureBase, HERO_TINT, OPACITY, clock_s, radius_m,
};
use crate::figures::Pose;
use crate::wire::{CreatureSize, Side};

const SQUARE_M: f32 = 1.524;

fn base(id: &str, side: Side, pose: Pose) -> FigureBase<'_> {
    FigureBase {
        id,
        centre: [2.0, 0.5, -3.0],
        size: CreatureSize::Medium,
        side,
        acting: false,
        pose,
        shown: 1.0,
    }
}

fn one(looks: &mut BaseLooks, figure: FigureBase<'_>, now_ms: f64) -> BaseInstance {
    let mut out = Vec::new();
    looks.instances(&[figure], SQUARE_M, now_ms, &mut out);
    out[0]
}

#[test]
fn a_medium_figure_s_smoke_fades_out_by_four_tenths_of_a_square_and_a_large_one_by_twice_that() {
    assert!((radius_m(CreatureSize::Medium, SQUARE_M) - 0.4 * SQUARE_M).abs() < 1e-6);
    assert!((radius_m(CreatureSize::Large, SQUARE_M) - 0.8 * SQUARE_M).abs() < 1e-6);
}

#[test]
fn heroes_and_foes_are_tinted_faintly_by_side_and_the_floor_shows_through() {
    let mut looks = BaseLooks::default();
    let hero = one(&mut looks, base("hero", Side::Heroes, Pose::Standing), 0.0);
    let foe = one(&mut looks, base("foe", Side::Enemies, Pose::Standing), 0.0);
    assert_eq!(hero[4..7], HERO_TINT);
    assert_eq!(foe[4..7], FOE_TINT);
    assert_eq!((hero[7], foe[7]), (OPACITY, OPACITY));
    const { assert!(OPACITY <= 0.35) };
    // Low saturation: no channel far from the tint's own grey.
    for tint in [HERO_TINT, FOE_TINT] {
        let spread = tint.iter().copied().fold(f32::MIN, f32::max)
            - tint.iter().copied().fold(f32::MAX, f32::min);
        assert!(spread < 0.5, "{tint:?}");
    }
}

#[test]
fn a_figure_that_falls_drains_to_grey_smoke_over_the_drain_and_takes_its_tint_back_on_rising() {
    let mut looks = BaseLooks::default();
    one(&mut looks, base("hero", Side::Heroes, Pose::Standing), 0.0);
    let falling = one(&mut looks, base("hero", Side::Heroes, Pose::Down), 1000.0);
    assert_eq!(falling[10], 0.0, "the drain starts where the tint was");
    let half = one(
        &mut looks,
        base("hero", Side::Heroes, Pose::Down),
        1000.0 + DRAIN_MS / 2.0,
    );
    assert!(half[10] > 0.4 && half[10] < 0.6, "{}", half[10]);
    let grey = one(
        &mut looks,
        base("hero", Side::Heroes, Pose::Dead),
        1000.0 + DRAIN_MS,
    );
    assert_eq!(grey[4..7], ASH_TINT);
    assert_eq!(grey[7], FALLEN_OPACITY);
    let risen_at = 1000.0 + DRAIN_MS * 2.0;
    one(
        &mut looks,
        base("hero", Side::Heroes, Pose::Standing),
        risen_at,
    );
    let risen = one(
        &mut looks,
        base("hero", Side::Heroes, Pose::Standing),
        risen_at + DRAIN_MS,
    );
    assert_eq!(risen[4..7], HERO_TINT);
}

#[test]
fn a_figure_already_dead_when_first_seen_is_grey_at_once_and_a_prone_one_keeps_its_tint() {
    let mut looks = BaseLooks::default();
    let dead = one(&mut looks, base("ghoul", Side::Enemies, Pose::Dead), 5000.0);
    assert_eq!(dead[10], 1.0);
    let prone = one(&mut looks, base("hero", Side::Heroes, Pose::Prone), 5000.0);
    assert_eq!(prone[10], 0.0);
}

#[test]
fn the_acting_figure_s_highlight_eases_in_and_out() {
    let mut looks = BaseLooks::default();
    let still = base("hero", Side::Heroes, Pose::Standing);
    let acting = FigureBase {
        acting: true,
        ..still
    };
    one(&mut looks, still, 0.0);
    assert_eq!(one(&mut looks, acting, 100.0)[9], 0.0);
    assert_eq!(one(&mut looks, acting, 100.0 + ACTING_EASE_MS)[9], 1.0);
    one(&mut looks, still, 2000.0);
    assert_eq!(one(&mut looks, still, 2000.0 + ACTING_EASE_MS)[9], 0.0);
}

#[test]
fn each_figure_keeps_its_own_phase_so_no_two_move_in_step() {
    let ids = [
        "hero_fighter",
        "hero_wizard",
        "goblin_1",
        "goblin_2",
        "goblin_3",
    ];
    let offsets: Vec<f32> = ids.iter().map(|id| clock_s(id, 0.0)).collect();
    for (index, offset) in offsets.iter().enumerate() {
        for other in &offsets[index + 1..] {
            assert!((offset - other).abs() > 0.5, "{offsets:?}");
        }
    }
    // The same figure's clock runs with the page's.
    assert!((clock_s("goblin_1", 2500.0) - clock_s("goblin_1", 0.0) - 2.5).abs() < 1e-3);
}

#[test]
fn a_figure_partly_hidden_from_the_camera_thins_its_smoke_and_one_that_left_is_forgotten() {
    let mut looks = BaseLooks::default();
    let hidden = FigureBase {
        shown: 0.25,
        ..base("hero", Side::Heroes, Pose::Standing)
    };
    assert!((one(&mut looks, hidden, 0.0)[7] - OPACITY * 0.25).abs() < 1e-6);
    one(&mut looks, base("hero", Side::Heroes, Pose::Down), 100.0);
    // Gone for a frame, then back: it starts settled, not mid-drain.
    let mut out = Vec::new();
    looks.instances(&[], SQUARE_M, 200.0, &mut out);
    assert!(out.is_empty());
    let back = one(&mut looks, base("hero", Side::Heroes, Pose::Down), 300.0);
    assert_eq!(back[10], 1.0);
}
