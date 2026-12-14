use crate::grid_glow::{
    BAND_M, CLIMB_COLOUR, DICE_LEVEL, DIM_MS, DROP_COLOUR, END_MS, FOCUS_EASE_MS, GridEdge,
    GridGlow, HEIGHT_MARKS_AT_START, HIGHLIGHT_MS, HIGHLIGHT_RISE_MS, Hold, LINE_LIFT_M,
    RETURN_FADE_MS, RETURN_REVEAL_MS, REVEAL_MS, SETTLE_MS, WALL_COLOUR, grid_edges,
};
use crate::wire::{DRAPE_POINTS, GridSource, GridView};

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
fn landing_light_shares_draped_seams_and_skips_missing_floor() {
    let mut board = grid();
    board.heights[2] = None;
    board.heights[3] = Some(1.7);
    board.drape_cm = vec![0; 60 * usize::from(DRAPE_POINTS).pow(2)];
    board.drape_cm[usize::from(DRAPE_POINTS) - 1] = 12;
    let tiles = crate::grid_glow::pulse_tiles(&board).collect::<Vec<_>>();
    assert_eq!(tiles.len(), 59);
    assert_eq!(tiles[0][1], tiles[1][0]);
    assert!((tiles[0][1][1] - LINE_LIFT_M - 0.06).abs() < 1e-4);
    assert!(tiles[2][1][1] - tiles[3][0][1] > 1.6);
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

/// A `cols` by `rows` grid of 1 m squares at `heights`, each square's drape points set by `drape`
/// (square index, x, z) in centimetres.
fn draped(
    cols: u16,
    rows: u16,
    heights: Vec<Option<f32>>,
    drape: impl Fn(usize, u16, u16) -> i8,
) -> GridView {
    let points = DRAPE_POINTS;
    let mut drape_cm = Vec::new();
    for square in 0..usize::from(cols) * usize::from(rows) {
        for z in 0..points {
            for x in 0..points {
                drape_cm.push(drape(square, x, z));
            }
        }
    }
    GridView {
        cols,
        rows,
        square_m: 1.0,
        origin_m: [0.0, 0.0, 0.0],
        heights,
        walls: Vec::new(),
        source: GridSource::Flat,
        drape_cm,
    }
}

/// The height of `edge`'s straight line over the floor point (`x`, `z`) lying along it.
fn line_height_at(edge: &GridEdge, x: f32, z: f32) -> f32 {
    let [from, to] = edge.ends;
    let length = (to[0] - from[0]).hypot(to[2] - from[2]);
    let share = (x - from[0]).hypot(z - from[2]) / length;
    from[1] + (to[1] - from[1]) * share
}

#[test]
fn each_side_over_rubble_is_one_straight_line_resting_on_its_highest_bump() {
    // One square: a 6 cm bump and a 4 cm dip along its north side, flat elsewhere.
    let grid = draped(1, 1, vec![Some(1.0)], |_, x, z| match (x, z) {
        (1, 0) => 6,
        (2, 0) => -4,
        _ => 0,
    });
    let edges = grid_edges(&grid);
    assert_eq!(edges.len(), 4, "one line per side, not one per drape point");
    let last = f32::from(DRAPE_POINTS - 1);
    for edge in &edges {
        for step in 0..DRAPE_POINTS {
            let along = f32::from(step) / last;
            let [from, to] = edge.ends;
            let (x, z) = (
                from[0] + (to[0] - from[0]) * along,
                from[2] + (to[2] - from[2]) * along,
            );
            // Only the north side (z = 0) has the bump and dip; corners are flat.
            let bump = [0.0, 0.06, -0.04, 0.0][usize::from(step)];
            let floor = 1.0 + if z.abs() < 1e-4 { bump } else { 0.0 };
            assert!(
                line_height_at(edge, x, z) >= floor + LINE_LIFT_M - 1e-4,
                "{edge:?} sinks into the floor at ({x}, {z})"
            );
        }
    }
    let north = edges
        .iter()
        .find(|edge| edge.ends.iter().all(|end| end[2].abs() < 1e-4))
        .expect("the north side");
    let highest = north.ends[0][1].max(north.ends[1][1]);
    assert!(
        highest < 1.0 + 0.06 + LINE_LIFT_M + 0.06,
        "it rests on the bump, not far above it: {north:?}"
    );
}

#[test]
fn lines_meeting_at_a_corner_share_its_height_so_the_outline_never_steps() {
    // A 2 by 2 floor, one level, with a bump in one square's middle side.
    let grid = draped(2, 2, vec![Some(0.0); 4], |square, x, z| {
        if square == 3 && x == 3 && z == 1 {
            8
        } else {
            0
        }
    });
    let edges = grid_edges(&grid);
    assert_eq!(edges.len(), 12, "every shared side is drawn once");
    for edge in &edges {
        for end in edge.ends {
            for other in edges.iter().flat_map(|other| other.ends) {
                if (other[0] - end[0]).abs() < 1e-4 && (other[2] - end[2]).abs() < 1e-4 {
                    assert!(
                        (other[1] - end[1]).abs() < 1e-5,
                        "{end:?} against {other:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_slope_s_lines_follow_it_straight() {
    // The floor rises 30 cm across the square toward +X.
    let grid = draped(1, 1, vec![Some(0.0)], |_, x, _| {
        i8::try_from(x * 10).unwrap()
    });
    let north = grid_edges(&grid)
        .into_iter()
        .find(|edge| edge.ends.iter().all(|end| end[2].abs() < 1e-4))
        .unwrap();
    let low = north.ends.iter().find(|end| end[0] < 0.5).unwrap();
    let high = north.ends.iter().find(|end| end[0] > 0.5).unwrap();
    assert!((low[1] - LINE_LIFT_M).abs() < 1e-4, "{north:?}");
    assert!((high[1] - (0.3 + LINE_LIFT_M)).abs() < 1e-4, "{north:?}");
}

#[test]
fn floors_a_step_apart_keep_their_own_lines_and_the_higher_side_carries_the_drop() {
    let grid = draped(2, 1, vec![Some(0.0), Some(0.8)], |_, _, _| 0);
    let edges = grid_edges(&grid);
    assert_eq!(
        edges.len(),
        8,
        "the side between them is drawn on both levels"
    );
    let between: Vec<&GridEdge> = edges
        .iter()
        .filter(|edge| edge.ends.iter().all(|end| (end[0] - 1.0).abs() < 1e-4))
        .collect();
    assert_eq!(between.len(), 2);
    let marked: Vec<f32> = between.iter().filter_map(|edge| edge.drop_m).collect();
    assert_eq!(marked.len(), 1, "one climb or drop mark");
    assert!((marked[0] - 0.8).abs() < 1e-5);
    let upper = between.iter().find(|edge| edge.drop_m.is_some()).unwrap();
    assert!(
        upper
            .ends
            .iter()
            .all(|end| (end[1] - (0.8 + LINE_LIFT_M)).abs() < 1e-4)
    );
    let lower = between.iter().find(|edge| edge.drop_m.is_none()).unwrap();
    assert!(
        lower
            .ends
            .iter()
            .all(|end| (end[1] - LINE_LIFT_M).abs() < 1e-4)
    );
}

#[test]
fn a_move_s_path_lights_its_squares_briefly_then_settles_back() {
    let mut glow = GridGlow::default();
    glow.reveal(&grid(), 0.0);
    let path = [[3.0, 1.0], [4.5, 1.0], [6.0, 1.0]];
    let event = glow.highlight(&path, 1.5, 5000.0);
    assert_eq!(
        (event.recipe, event.duration_ms),
        ("grid:highlight", HIGHLIGHT_MS)
    );
    const { assert!(HIGHLIGHT_MS >= 700.0 && HIGHLIGHT_MS <= 900.0) };
    let at = |ms: f64| glow.uniform(ms);
    assert_eq!(at(4999.0)[15], 0.0, "nothing before it starts");
    assert_eq!(at(5000.0 + HIGHLIGHT_RISE_MS)[15], 1.0);
    assert!(at(5000.0 + HIGHLIGHT_MS * 0.6)[15] < 1.0);
    assert_eq!(at(5000.0 + HIGHLIGHT_MS)[15], 0.0, "settled back");
    // It covers the path and a square round it.
    assert_eq!([at(5100.0)[12], at(5100.0)[13]], [4.5, 1.0]);
    assert!((at(5100.0)[14] - 3.0).abs() < 1e-5);
}

#[test]
fn the_light_gathers_round_the_acting_figure_follows_it_and_evens_out_without_one() {
    let mut glow = GridGlow::default();
    glow.set_focus(Some([2.0, 3.0]), 1000.0);
    let start = glow.uniform(1000.0);
    assert_eq!([start[8], start[9], start[10]], [2.0, 3.0, 0.0]);
    assert_eq!(glow.uniform(1000.0 + FOCUS_EASE_MS)[10], 1.0);
    // It glides after a walker rather than jumping.
    glow.set_focus(Some([8.0, 3.0]), 1100.0);
    let gliding = glow.uniform(1100.0)[8];
    assert!(gliding > 2.0 && gliding < 8.0, "{gliding}");
    for step in 1..=60 {
        glow.set_focus(Some([8.0, 3.0]), 1100.0 + f64::from(step) * 50.0);
    }
    assert!((glow.uniform(4100.0)[8] - 8.0).abs() < 0.01);
    glow.set_focus(None, 5000.0);
    assert_eq!(glow.uniform(5000.0 + FOCUS_EASE_MS)[10], 0.0);
}

/// The value of `name`, a float `const` in `source`.
fn shader_constant(source: &str, name: &str) -> f32 {
    let module = naga::front::wgsl::parse_str(source).expect("the shader parses");
    let (_, constant) = module
        .constants
        .iter()
        .find(|(_, constant)| constant.name.as_deref() == Some(name))
        .unwrap_or_else(|| panic!("{name} is a constant"));
    match module.global_expressions[constant.init] {
        naga::Expression::Literal(naga::Literal::F32(value)) => value,
        ref other => panic!("{name} is {other:?}"),
    }
}

#[test]
fn the_grid_at_rest_is_a_faint_hairline_with_a_low_glow() {
    let source = include_str!("grid.wgsl");
    let constant = |name: &str| shader_constant(source, name);
    assert!(
        constant("CORE_MAX_M") <= 0.015,
        "a hairline, never over 1.5 cm"
    );
    let alpha = constant("MARK_ALPHA");
    assert!((0.18..=0.25).contains(&alpha), "{alpha}");
    assert!(
        constant("MARK_BETWEEN") < 0.3,
        "the sides between the marks barely show"
    );
    let curtain = constant("MARK_CURTAIN_M");
    assert!((0.03..=0.04).contains(&curtain), "{curtain}");
    assert!(
        constant("FAR_SHARE") < 0.2,
        "the far grid dissolves into the scan"
    );
}

#[test]
fn the_height_marks_start_hidden_and_never_draw_solid_dark_slabs() {
    // Evaluation round 5: 0.95-opaque near-black wall ticks over raised rubble read as slabs.
    const { assert!(!HEIGHT_MARKS_AT_START) };
    for colour in [WALL_COLOUR, CLIMB_COLOUR, DROP_COLOUR] {
        assert!(colour[3] <= 0.6, "{colour:?} is translucent");
    }
}
