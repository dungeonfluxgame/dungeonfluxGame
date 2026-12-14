use crate::motion::{
    HOP_M, LUNGE_MS, Lunge, STEP_MS, Walk, around_occupied, heading_between, nearest_foe,
    space_centre,
};
use crate::wire::{CombatantView, CreatureSize, GridSource, GridView, Side};

fn grid() -> GridView {
    let mut heights = vec![Some(0.0); 16];
    heights[5] = Some(0.6);
    GridView {
        cols: 4,
        rows: 4,
        square_m: 1.5,
        origin_m: [0.0, 0.0, 0.0],
        heights,
        walls: Vec::new(),
        source: GridSource::Voxels,
        drape_cm: Vec::new(),
    }
}

#[test]
fn arrival_avoids_a_fallen_torso_without_leaving_the_destination() {
    let centre = [2., 0.1, 4.];
    for angle in 0..36 {
        let (x, z) = (angle as f32 * 0.174533).sin_cos();
        let chest = [2. + x * 0.4, 0.23, 4. + z * 0.4];
        let at = crate::motion::beside_fallen(centre, [0., 0., 4.], Some(chest), 1.524);
        let (dx, dz) = (at[0] - 2., at[2] - 4.);
        assert!(dx.abs() < 0.62 && dz.abs() < 0.62 && dx <= 0.);
        assert!(dx.hypot(dz) > 0.60 && (dx * x + dz * z).abs() < 1e-5);
    }
}

#[test]
fn a_space_centre_stands_on_its_floor_and_covers_its_size() {
    let grid = grid();
    assert_eq!(
        space_centre(&grid, 0, 0, CreatureSize::Medium),
        [0.75, 0.0, 0.75]
    );
    assert_eq!(
        space_centre(&grid, 1, 1, CreatureSize::Small),
        [2.25, 0.6, 2.25]
    );
    assert_eq!(
        space_centre(&grid, 0, 0, CreatureSize::Large),
        [1.5, 0.6, 1.5],
        "a Large creature covers 2x2 and stands on the highest floor"
    );
}

#[test]
fn a_walk_goes_square_by_square_at_its_pace() {
    let walk = Walk::along([0.0, 0.0, 0.0], &[[1.0, 0.0, 0.0], [1.0, 0.6, 1.0]], 1000.0);
    assert_eq!(walk.at(1000.0), [0.0, 0.0, 0.0]);
    let halfway = walk.at(1000.0 + STEP_MS * 0.5);
    assert_eq!([halfway[0], halfway[2]], [0.5, 0.0]);
    assert!(
        (halfway[1] - HOP_M).abs() < 1e-5,
        "it hops at the middle of each step: {halfway:?}"
    );
    let up = walk.at(1000.0 + STEP_MS * 1.5);
    assert!(
        (up[1] - 0.3 - HOP_M).abs() < 1e-5,
        "it follows the floor up: {up:?}"
    );
    assert!(walk.moving(1000.0 + STEP_MS * 1.9));
    assert!(!walk.moving(1000.0 + STEP_MS * 2.0));
    assert_eq!(walk.at(9999.0), [1.0, 0.6, 1.0]);
    let east = walk.heading(1000.0).expect("walking east");
    assert!((east - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    assert_eq!(
        walk.heading(9999.0),
        Some(0.0),
        "the last leg went toward +Z"
    );
    assert_eq!(Walk::still([1.0, 0.0, 1.0]).heading(0.0), None);
}

#[test]
fn a_paced_walk_takes_its_own_time_a_square_and_does_not_hop() {
    let walk =
        Walk::along([0.0, 0.0, 0.0], &[[1.0, 0.0, 0.0], [2.0, 0.0, 0.0]], 1000.0).paced(700.0);
    assert_eq!(walk.at(1000.0 + 350.0), [0.5, 0.0, 0.0]);
    assert!(walk.moving(1000.0 + 1399.0));
    assert_eq!(walk.finished_ms(), 1000.0 + 1400.0);
}

#[test]
fn a_long_move_builds_speed_through_the_gaits_and_brakes_once() {
    let path: Vec<_> = (1..=6).map(|i| [0., 0., i as f32 * 1.524]).collect();
    let walk = Walk::along([0.; 3], &path, 800.).travel_on_grid(425., 1.524);
    assert!(!walk.moving(790.));
    let speed = |t: f64| walk.travel_frame(t + 790., t + 800.).unwrap().speed_m_s;
    assert!(speed(10.) < 0.05);
    assert!((0.7..1.35).contains(&speed(340.)));
    assert!((1.8..2.5).contains(&speed(550.)));
    assert!((3.3..3.6).contains(&speed(950.)));
    let end = walk.finished_ms();
    assert!(speed(end - 800.) < 0.05);
    assert!(!walk.moving(end));
    assert_eq!(walk.at(end), walk.destination());
    for fps in [24., 30., 60., 144.] {
        let mut t = 800.;
        let mut distance = 0.;
        while t < end {
            let next = (t + 1000. / fps).min(end);
            let f = walk.travel_frame(t, next).unwrap();
            assert!(f.speed_m_s >= 0. && f.speed_m_s <= 3.5);
            distance += f64::from(f.speed_m_s) * (next - t) / 1000.;
            assert!((walk.at(next)[2] - distance as f32).abs() < 0.0001);
            t = next;
        }
    }
}

#[test]
fn diagonal_routes_buy_time_instead_of_raising_cadence() {
    let east = Walk::along([0.; 3], &[[1.5, 0., 0.]], 0.).travel_on_grid(1100., 1.5);
    let diag = Walk::along([0.; 3], &[[1.5, 0., 1.5]], 0.).travel_on_grid(1100., 1.5);
    assert!(diag.finished_ms() - east.finished_ms() > 440.);
    let speed = |w: &Walk| w.travel_frame(480., 500.).unwrap().speed_m_s;
    assert!((speed(&east) - speed(&diag)).abs() < 0.001);
    assert!(speed(&east) < 1.4);
}

#[test]
fn a_lunge_reaches_out_and_comes_back() {
    let lunge = Lunge {
        heading: heading_between([0.0, 0.0, 0.0], [0.0, 0.0, 3.0]).expect("toward +Z"),
        started_ms: 0.0,
    };
    assert_eq!(lunge.offset(-1.0), [0.0; 3]);
    let middle = lunge.offset(LUNGE_MS * 0.5);
    assert!(middle[2] > 0.3 && middle[0].abs() < 1e-5, "{middle:?}");
    assert_eq!(lunge.offset(LUNGE_MS), [0.0; 3]);
    assert!(lunge.active(10.0) && !lunge.active(LUNGE_MS));
}

fn line(kind: &str, actor: &str, path: Vec<[u16; 2]>) -> crate::wire::FeedLine {
    crate::wire::FeedLine {
        seq: 1,
        kind: kind.to_owned(),
        text: String::new(),
        actor: Some(actor.to_owned()),
        target: None,
        path,
        shots: Vec::new(),
        area: None,
        cue: None,
        motions: Vec::new(),
    }
}

#[test]
fn an_attack_before_a_move_in_the_same_read_is_acted_out_first() {
    use crate::motion::{attacks_before_moving, moves_after};
    let lines = [
        line("attack_roll", "wren", Vec::new()),
        line("move", "wren", vec![[1, 2]]),
        line("move", "goblin", vec![[3, 2]]),
        line("attack_roll", "goblin", Vec::new()),
    ];
    let lines: Vec<&crate::wire::FeedLine> = lines.iter().collect();
    assert!(attacks_before_moving(&lines, "wren", "attack_roll"));
    assert!(
        !attacks_before_moving(&lines, "goblin", "attack_roll"),
        "it moved, then attacked"
    );
    assert!(!attacks_before_moving(&lines, "kaelen", "attack_roll"));
    assert!(moves_after(&lines, 0, "wren"));
    assert!(!moves_after(&lines, 1, "wren"));
    assert!(moves_after(&lines, 0, "goblin"));
    assert!(!moves_after(&lines, 3, "goblin"));
}

fn fighter(id: &str, side: Side, (col, row): (u16, u16), hit_points: i64) -> CombatantView {
    CombatantView {
        id: id.to_owned(),
        name: id.to_owned(),
        side,
        kind: "x".to_owned(),
        size: CreatureSize::Medium,
        col,
        row,
        hit_points,
        maximum: 10,
        temporary: 0,
        conditions: Vec::new(),
        death_saves: None,
        visual: None,
    }
}

#[test]
fn arrivals_use_only_the_live_wave_and_stagger_from_the_reported_rim() {
    use crate::motion::{reinforcement_entry, reinforcement_wave};
    let lines = [
        line("initiative", "a", vec![]),
        line("reinforcement", "a", vec![[3, 0], [2, 0]]),
        line("reinforcement", "b", vec![[3, 1], [2, 1]]),
        line("reinforcement", "c", vec![]),
    ];
    let fresh: Vec<_> = lines.iter().collect();
    assert!(reinforcement_wave(&fresh, true).is_empty());
    let wave = reinforcement_wave(&fresh, false);
    assert_eq!(wave.len(), 3);
    let entry =
        |who, row| reinforcement_entry(&wave, &fighter(who, Side::Enemies, (2, row), 10), &grid());
    assert_eq!(entry("a", 0), Some(([5.25, 0., 0.75], 0.)));
    assert_eq!(entry("b", 1), Some(([5.25, 0., 2.25], 70.)));
    assert_eq!(entry("b", 2), None);
    assert_eq!(entry("c", 2), None);
}

#[test]
fn a_figure_faces_its_nearest_standing_foe_on_the_grid() {
    let hero = fighter("hero", Side::Heroes, (0, 0), 10);
    let mut all = vec![
        hero.clone(),
        fighter("ally", Side::Heroes, (1, 0), 10),
        // Three squares away on the diagonal: the grid counts it as three.
        fighter("goblin-far", Side::Enemies, (3, 3), 10),
        // Three squares straight along a row: as near on the grid, nearer in a line.
        fighter("goblin-near", Side::Enemies, (3, 0), 10),
        fighter("goblin-down", Side::Enemies, (1, 1), 0),
    ];
    let foe = |all: &[CombatantView]| nearest_foe(&hero, all).map(|foe| foe.id.clone());
    assert_eq!(
        foe(&all).as_deref(),
        Some("goblin-near"),
        "the downed one does not count"
    );
    all[3].conditions.push("dead".to_owned());
    assert_eq!(foe(&all).as_deref(), Some("goblin-far"));
    all[2].hit_points = 0;
    assert_eq!(foe(&all), None, "no foe stands");
}

#[test]
fn a_walk_steps_around_a_square_someone_stands_on_and_ends_where_it_should() {
    // Along +X through three squares, the middle one taken.
    let start = [0.0, 0.0, 0.0];
    let mut points = vec![[1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [3.0, 0.0, 0.0]];
    around_occupied(start, &mut points, &[false, true, true], 0.45);
    assert_eq!(points[0], [1.0, 0.0, 0.0], "a free square keeps its centre");
    assert_eq!(points[1][0], 2.0);
    assert!(
        (points[1][2].abs() - 0.45).abs() < 1e-6,
        "the taken square is passed beside: {:?}",
        points[1]
    );
    assert_eq!(
        points[2],
        [3.0, 0.0, 0.0],
        "the walk still ends on its square"
    );
}

#[test]
fn lua_aim_uses_the_acting_skeleton_and_ignores_a_defenders_reply() {
    use crate::motion::Aim;
    let mut event = line("attack_roll", "hero", vec![]);
    let cue = |id, actor: &str, target: &str| crate::wire::MotionCueView {
        id,
        actor: actor.into(),
        target: Some(target.into()),
        motion: Some("thrust".into()),
        weapon_class: None,
        clip: None,
        variation: 0,
        looped: false,
        stop: false,
        delay_ms: 0,
        duration_ms: 1000,
        release_ms: None,
    };
    event.motions = vec![cue(1, "hero", "wolf"), cue(2, "wolf", "hero")];
    assert_eq!(Aim::action_target(&event), Some("wolf"));
    event.target = Some("goblin".into());
    assert_eq!(Aim::action_target(&event), Some("goblin"));
    event.target = None;
    event.motions[0].stop = true;
    assert_eq!(Aim::action_target(&event), None);
}

#[test]
fn only_a_bystander_inside_the_flight_ducks_and_recovers() {
    use crate::motion::duck_share;
    let (a, b) = ([0.; 3], [3., 0., 3.]);
    let middle = [1.5, 0., 1.5];
    assert_eq!(duck_share(a, b, middle, 300.), 1.);
    for p in [a, b, [3., 0., 0.], [1.5, -1., 1.5], [4., 0., 4.]] {
        assert_eq!(duck_share(a, b, p, 300.), 0.);
    }
    assert_eq!(duck_share(a, b, middle, 1200.), 0.);
    assert_eq!(duck_share(a, b, middle, -800.), 0.);
    assert!((0.1..0.9).contains(&duck_share(a, b, middle, 750.)));
}

#[test]
fn a_defender_turns_to_an_actual_approach_and_releases_it_after_landing() {
    use crate::motion::Approach;
    let watcher = fighter("watcher", Side::Heroes, (0, 0), 10);
    let rival = fighter("incoming", Side::Enemies, (1, 0), 10);
    let ally = fighter("ally", Side::Heroes, (1, 0), 10);
    let path = Walk::along([7.5, 0., 0.], &[[1.5, 0., 0.]], 250.).paced(2000.);
    let sees = |foe: &CombatantView, walk: &Walk, time| {
        let approaches = Approach::sample(foe, walk, time)
            .into_iter()
            .collect::<Vec<_>>();
        Approach::closest(&approaches, &watcher, [0.; 3], 1.5, None).is_some()
    };
    assert!(
        !sees(&rival, &path, 260.),
        "server destination is still distant"
    );
    assert!(sees(&rival, &path, 1450.), "look before the last step");
    assert!(sees(&rival, &path, 3000.), "hold through the landing");
    assert!(!sees(&rival, &path, 4000.));
    assert!(!sees(&ally, &path, 1450.));
    let retreat = Walk::along([1., 0., 0.], &[[2., 0., 0.]], 0.).paced(950.);
    assert!(!sees(&rival, &retreat, 450.));
    let mut down = rival.clone();
    down.hit_points = 0;
    assert!(!sees(&down, &path, 1450.));
    let mut large = rival.clone();
    large.size = CreatureSize::Large;
    let broad = Walk::along([5., 0., 0.], &[[3., 0., 0.]], 0.).paced(950.);
    assert!(!sees(&rival, &broad, 500.));
    assert!(sees(&large, &broad, 500.));
}

#[test]
fn defending_holds_the_attacker_after_the_walk_then_recalls_the_last_hit() {
    let guard = fighter("guard", Side::Heroes, (0, 0), 10);
    let mut foes = vec![
        fighter("last", Side::Enemies, (1, 0), 10),
        fighter("attacker", Side::Enemies, (2, 1), 10),
    ];
    let mut aim = crate::motion::Aim::default();
    let pick = |aim: &mut crate::motion::Aim, foes: &[CombatantView], time| {
        aim.select(&guard, foes, time, false, |_| false)
            .unwrap()
            .id
            .clone()
    };
    aim.attack("last", true, 200.);
    aim.defend("attacker", 900.);
    assert_eq!(pick(&mut aim, &foes, 100.), "last");
    assert_eq!(pick(&mut aim, &foes, 250.), "attacker");
    assert_eq!(pick(&mut aim, &foes, 1510.), "attacker");
    assert!(aim.locked());
    aim.hold_guard(Some("attacker"), 1650.);
    assert_eq!(pick(&mut aim, &foes, 1650.), "attacker");
    aim.hold_guard(Some("last"), 1810.);
    assert_eq!(pick(&mut aim, &foes, 1810.), "last");
    assert!(!aim.locked());
    aim.defend("attacker", 2200.);
    foes[1].hit_points = 0;
    assert_eq!(pick(&mut aim, &foes, 1800.), "last");
    assert!(!aim.locked());
}

#[test]
fn the_current_duel_faces_each_other_even_when_a_later_blow_is_known() {
    use crate::motion::Aim;
    let hero = fighter("hero", Side::Heroes, (0, 0), 10);
    let near = fighter("near", Side::Enemies, (1, 0), 10);
    let far = fighter("far", Side::Enemies, (4, 0), 10);
    let cast = [hero, near, far];
    let mut aim = Aim::default();
    aim.attack("near", false, 1100.);
    aim.attack("far", true, 3100.);
    let pair = Some(("hero", "near"));
    let opponent = |i: usize| Aim::duel(&cast[i], &cast, pair, |_| false).map(|c| c.id.as_str());
    assert_eq!(opponent(0), Some("near"));
    assert_eq!(opponent(1), Some("hero"));
    assert_eq!(opponent(2), None);
    assert_eq!(
        aim.select(&cast[0], &cast, 1300., false, |_| false)
            .unwrap()
            .id,
        "far"
    );
}

#[test]
fn lethal_contact_keeps_the_attacker_facing_the_fall_until_recovery_ends() {
    use crate::motion::Aim;
    let hero = fighter("hero", Side::Heroes, (0, 0), 10);
    let mut victim = fighter("victim", Side::Enemies, (0, 1), 0);
    victim.conditions.push("dead".into());
    let next = fighter("next", Side::Enemies, (1, 0), 10);
    let cast = [hero, victim, next];
    let mut aim = Aim::default();
    aim.attack("victim", true, 1200.);
    let pair = Some(("hero", "victim"));
    // The host already sent zero HP, but the die has not revealed it yet.
    let pending = |id: &str| id == "victim";
    assert_eq!(
        aim.select(&cast[0], &cast, 990., false, pending)
            .unwrap()
            .id,
        "victim"
    );
    // On reveal the ordinary selection must forget the dead enemy. Only
    // the rendered exchange keeps looking at the original recipient.
    let facing = |aim: &mut Aim, now, duel| {
        let foe = aim.select(&cast[0], &cast, now, false, |_| false);
        Aim::duel(&cast[0], &cast, duel, |_| false)
            .or(foe)
            .unwrap()
            .id
            .as_str()
    };
    assert_eq!(facing(&mut aim, 1000., pair), "victim");
    assert!(!aim.locked());
    aim.attack("next", true, 2200.);
    assert_eq!(facing(&mut aim, 1450., pair), "victim");
    assert_eq!(facing(&mut aim, 1600., None), "next");
    assert!(aim.locked());
    // A defeated attacker cannot take the survivor's attention, and a
    // missing figure or an ally cannot be held through recovery.
    for pair in [("victim", "hero"), ("hero", "absent"), ("hero", "hero")] {
        assert!(Aim::duel(&cast[0], &cast, Some(pair), |_| false).is_none());
    }
}

#[test]
fn aim_locks_the_action_then_recalls_only_a_valid_hit() {
    use crate::motion::Aim;
    let hero = fighter("hero", Side::Heroes, (0, 0), 10);
    let mut foes = vec![
        fighter("near", Side::Enemies, (1, 0), 10),
        fighter("far", Side::Enemies, (4, 0), 10),
        fighter("ally", Side::Heroes, (0, 1), 10),
    ];
    let mut aim = Aim::default();
    let choose = |aim: &mut Aim, foes: &[CombatantView], t| {
        aim.select(&hero, foes, t, false, |_| false)
            .map(|f| f.id.clone())
    };
    assert_eq!(choose(&mut aim, &foes, 0.).as_deref(), Some("near"));
    aim.attack("far", true, 500.);
    assert_eq!(choose(&mut aim, &foes, 600.).as_deref(), Some("far"));
    aim.attack("near", false, 900.);
    assert_eq!(choose(&mut aim, &foes, 800.).as_deref(), Some("near"));
    assert!(aim.locked());
    assert_eq!(choose(&mut aim, &foes, 901.).as_deref(), Some("far"));
    foes[1].conditions.push("unconscious".to_owned());
    assert_eq!(choose(&mut aim, &foes, 920.).as_deref(), Some("near"));
    foes[1].conditions.clear();
    assert_eq!(choose(&mut aim, &foes, 930.).as_deref(), Some("near"));
    aim.attack("far", true, 2000.);
    foes[1].hit_points = 0;
    assert_eq!(
        aim.select(&hero, &foes, 940., false, |id| id == "far")
            .unwrap()
            .id,
        "far"
    );
    assert_eq!(choose(&mut aim, &foes, 950.).as_deref(), Some("near"));
    foes[1].hit_points = 10;
    aim.attack("far", true, 3000.);
    assert!(aim.select(&hero, &foes, 960., true, |_| false).is_none());
    assert_eq!(choose(&mut aim, &foes, 970.).as_deref(), Some("near"));
    foes[0].hit_points = 0;
    foes[1].hit_points = 0;
    assert!(choose(&mut aim, &foes, 980.).is_none());
}
