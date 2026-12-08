use crate::grid_glow::{
    BAND_M, DICE_LEVEL, DIM_MS, END_MS, GridGlow, Hold, RETURN_FADE_MS, RETURN_REVEAL_MS,
    REVEAL_MS, SETTLE_MS,
};
use crate::wire::{GridSource, GridView};

fn grid() -> GridView {
    GridView {
        cols: 10,
        rows: 6,
        square_m: 1.5,
        origin_m: [2.0, 0.0, -1.0],
        heights: vec![Some(0.0); 60],
        walls: Vec::new(),
        source: GridSource::Flat,
        drape_cm: Vec::new(),
    }
}

#[test]
fn a_new_grid_ripples_out_from_its_centre() {
    let mut glow = GridGlow::default();
    let event = glow.reveal(&grid(), 1000.0);
    assert_eq!(event.recipe, "grid:reveal");
    let start = glow.uniform(1000.0);
    assert_eq!(start[1], 0.0);
    assert_eq!(start[2], 1.0);
    assert_eq!([start[4], start[5]], [9.5, 3.5]);
    assert!((start[3] - 15.0_f32.hypot(9.0) * 0.5).abs() < 1e-4);
    let middle = glow.uniform(1000.0 + REVEAL_MS / 2.0);
    assert!(middle[1] > 0.4 && middle[1] < 0.6);
    assert_eq!(glow.uniform(1000.0 + REVEAL_MS)[1], 1.0);
    assert_eq!(glow.uniform(1000.0 + REVEAL_MS)[6], BAND_M);
}

#[test]
fn a_moment_dims_the_lines_and_the_end_of_it_ripples_them_back() {
    let mut glow = GridGlow::default();
    glow.reveal(&grid(), 0.0);
    assert_eq!(
        glow.set_hold(Hold::Moment, 5000.0).unwrap().recipe,
        "grid:dim"
    );
    assert!(glow.set_hold(Hold::Moment, 5100.0).is_none());
    let half = glow.uniform(5000.0 + DIM_MS / 2.0)[2];
    assert!(half > 0.3 && half < 0.7);
    assert_eq!(glow.uniform(5000.0 + DIM_MS)[2], 0.0);
    assert!(glow.set_hold(Hold::Clear, 9000.0).is_none());
    let back = glow.set_hold(Hold::Clear, 9000.0 + SETTLE_MS).unwrap();
    assert_eq!(
        (back.recipe, back.duration_ms),
        ("grid:return", RETURN_REVEAL_MS)
    );
    let after = glow.uniform(9000.0 + SETTLE_MS);
    assert_eq!((after[1], after[2]), (0.0, 1.0));
    assert_eq!(glow.uniform(9000.0 + SETTLE_MS + RETURN_REVEAL_MS)[1], 1.0);
}

#[test]
fn a_dice_moment_only_dims_the_lines_part_way() {
    let mut glow = GridGlow::default();
    glow.reveal(&grid(), 0.0);
    assert_eq!(
        glow.set_hold(Hold::Dice, 5000.0).unwrap().recipe,
        "grid:dip"
    );
    assert_eq!(glow.uniform(5000.0 + DIM_MS)[2], DICE_LEVEL);
    const { assert!(DICE_LEVEL > 0.3 && DICE_LEVEL < 0.45) };
    // The opening or a finisher then takes the rest.
    assert_eq!(
        glow.set_hold(Hold::Moment, 6000.0).unwrap().recipe,
        "grid:dim"
    );
    assert_eq!(glow.uniform(6000.0 + DIM_MS)[2], 0.0);
}

#[test]
fn a_dice_moment_right_after_a_full_dim_eases_up_with_no_return() {
    let mut glow = GridGlow::default();
    glow.reveal(&grid(), 0.0);
    glow.set_hold(Hold::Moment, 5000.0);
    // The opening ends and a dice moment starts a frame later: no return starts in between.
    assert!(glow.set_hold(Hold::Clear, 9000.0).is_none());
    let event = glow.set_hold(Hold::Dice, 9033.0).unwrap();
    assert_eq!(event.recipe, "grid:dip");
    assert_eq!(glow.uniform(9033.0 + DIM_MS)[2], DICE_LEVEL);
    assert_eq!(glow.uniform(9033.0 + DIM_MS)[1], 1.0);
}

#[test]
fn a_return_waits_for_the_lines_to_be_wanted_for_a_while_and_brightens_from_where_they_were() {
    let mut glow = GridGlow::default();
    glow.reveal(&grid(), 0.0);
    glow.set_hold(Hold::Dice, 5000.0);
    assert!(glow.set_hold(Hold::Clear, 8000.0).is_none());
    // A new moment inside the wait restarts it.
    assert!(glow.set_hold(Hold::Dice, 8300.0).is_none());
    assert!(glow.set_hold(Hold::Clear, 8400.0).is_none());
    assert!(
        glow.set_hold(Hold::Clear, 8400.0 + SETTLE_MS - 1.0)
            .is_none()
    );
    let back = glow.set_hold(Hold::Clear, 8400.0 + SETTLE_MS).unwrap();
    assert_eq!(
        (back.recipe, back.duration_ms),
        ("grid:return", RETURN_FADE_MS)
    );
    let start = 8400.0 + SETTLE_MS;
    assert_eq!(glow.uniform(start)[2], DICE_LEVEL);
    assert_eq!(glow.uniform(start + RETURN_FADE_MS)[2], 1.0);
    assert_eq!(glow.uniform(start)[1], 1.0);
}

#[test]
fn the_end_of_the_battle_fades_the_lines_slowly() {
    let mut glow = GridGlow::default();
    glow.reveal(&grid(), 0.0);
    let event = glow.set_hold(Hold::Ended, 8000.0).unwrap();
    assert_eq!((event.recipe, event.duration_ms), ("grid:fade_out", END_MS));
    assert!(glow.uniform(8000.0 + END_MS * 0.5)[2] > 0.3);
    assert_eq!(glow.uniform(8000.0 + END_MS)[2], 0.0);
}
