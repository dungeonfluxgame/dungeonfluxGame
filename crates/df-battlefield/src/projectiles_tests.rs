use crate::projectiles::{Flight, add_missile, distance, miss_point, spin_at, spins};
use crate::vfx::Model;

#[test]
fn both_cord_segments_reach_the_nock_and_their_respective_ends() {
    let mut mesh = Vec::new();
    let top = [0.5, 1.8, 0.];
    let hand = [0., 1., 0.1];
    let bottom = [0.45, 0.2, 0.];
    crate::projectiles::add_string(&mut mesh, top, hand, bottom);
    for (segment, end) in mesh.chunks_exact(mesh.len() / 2).zip([top, bottom]) {
        for target in [hand, end] {
            assert!(
                segment
                    .iter()
                    .any(|v| (0..3).all(|i| (v[i] - target[i]).abs() < 0.004))
            );
        }
    }
}

#[test]
fn a_flight_runs_from_its_start_to_its_end_rising_its_arc_at_the_middle() {
    let flight = Flight {
        from: [0.0, 1.0, 0.0],
        to: [10.0, 1.0, 0.0],
        arc_m: 0.6,
    };
    assert_eq!(flight.at(0.0), flight.from);
    assert_eq!(flight.at(1.0), flight.to);
    let middle = flight.at(0.5);
    assert!((middle[1] - 1.6).abs() < 1e-5 && (middle[0] - 5.0).abs() < 1e-5);
    let rising = flight.direction(0.1);
    let falling = flight.direction(0.9);
    assert!(rising[1] > 0.0 && falling[1] < 0.0);
    assert!((flight.length_m() - 10.0).abs() < 1e-5);
}

#[test]
fn a_miss_lands_past_its_aim_to_one_side_on_the_floor() {
    let from = [0.0, 1.2, 0.0];
    let aim = [6.0, 1.2, 0.0];
    let left = miss_point(from, aim, 0.0, 0.2);
    let right = miss_point(from, aim, 0.0, 0.7);
    for point in [left, right] {
        assert!(point[0] > aim[0] + 2.0, "past the target");
        assert_eq!(point[1], 0.0, "on the floor");
        assert!(distance(point, aim) < 3.0);
    }
    assert!(left[2] * right[2] < 0.0, "the seed picks the side");
}

#[test]
fn thrown_blades_spin_and_arrows_fly_straight() {
    assert!(spins(Model::Dagger) && spins(Model::Handaxe));
    assert!(!spins(Model::Arrow) && !spins(Model::Stone));
    assert_eq!(spin_at(Model::Arrow, 500.0), 0.0);
    let turned = spin_at(Model::Handaxe, 1000.0 / 3.0);
    assert!(
        (turned - std::f32::consts::TAU).abs() < 1e-4,
        "a turn every third of a second"
    );
}

#[test]
fn every_model_keeps_a_fixed_set_of_triangles_throughout_flight() {
    for model in [
        Model::Arrow,
        Model::Quarrel,
        Model::Javelin,
        Model::Handaxe,
        Model::Dagger,
        Model::Stone,
    ] {
        let mut start = Vec::new();
        add_missile(&mut start, model, [0.0, 1.0, 0.0], [1.0, 0.0, 0.0], 0.0);
        let mut later = Vec::new();
        add_missile(&mut later, model, [3.0, 1.4, 0.0], [0.8, 0.6, 0.0], 2.0);
        assert!(
            !start.is_empty() && start.len().is_multiple_of(3),
            "{model:?} is whole triangles"
        );
        assert_eq!(start.len(), later.len());
        let reach = start
            .iter()
            .map(|vertex| distance([vertex[0], vertex[1], vertex[2]], [0.0, 1.0, 0.0]))
            .fold(0.0, f32::max);
        assert!(
            reach < 1.2,
            "{model:?} is missile-sized, reaching {reach} m"
        );
    }
}

#[test]
fn fletched_profiles_have_distinct_silhouettes_and_stable_history() {
    let profile = |model, base| {
        let mut v = Vec::new();
        add_missile(&mut v, model, base, [0.0, 0.0, 1.0], 0.0);
        v
    };
    let span = |v: &[crate::figures::Vertex]| {
        let tip = v.iter().map(|p| p[2]).fold(0.0, f32::max);
        let rear = v.iter().map(|p| p[2]).fold(0.0, f32::min);
        assert!(
            v.iter()
                .filter(|p| p[2] == tip)
                .all(|p| p[0] == 0.0 && p[1] == 0.0)
        );
        tip - rear
    };
    let arrow = profile(Model::Arrow, [0.0; 3]);
    let bolt = profile(Model::Quarrel, [0.0; 3]);
    assert!(span(&arrow) > 1.4 * span(&bolt));
    for model in [Model::Arrow, Model::Quarrel] {
        let now = profile(model, [0.0; 3]);
        let moved = profile(model, [2.0, 0.0, 0.0]);
        for (a, b) in now.iter().zip(moved) {
            assert!((a[0] + 2.0 - b[0]).abs() < 1e-6);
            assert_eq!(a[1..], b[1..]);
        }
    }
}
