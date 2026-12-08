use std::collections::BTreeSet;

use crate::solids::{Solid, dot, label_text, subtract};
use crate::wire::DieKind;

#[test]
fn every_die_is_a_closed_convex_solid_with_flat_faces() {
    for kind in DieKind::ALL {
        let solid = Solid::of(kind);
        let face_count = if kind == DieKind::D4 {
            4
        } else {
            kind.sides() as usize
        };
        assert_eq!(solid.faces.len(), face_count, "{kind:?} faces");
        let edges: BTreeSet<(usize, usize)> = solid
            .faces
            .iter()
            .flat_map(|face| {
                (0..face.len()).map(move |index| {
                    let (a, b) = (face[index], face[(index + 1) % face.len()]);
                    (a.min(b), a.max(b))
                })
            })
            .collect();
        let euler = solid.corners.len() as i64 - edges.len() as i64 + face_count as i64;
        assert_eq!(euler, 2, "{kind:?} is not a closed solid");
        for (face, normal) in solid.faces.iter().zip(&solid.normals) {
            assert!(face.len() >= 3, "{kind:?} face {face:?}");
            let plane = dot(solid.corners[face[0]], *normal);
            for corner in face {
                assert!((dot(solid.corners[*corner], *normal) - plane).abs() < 1e-4);
            }
            for corner in &solid.corners {
                assert!(
                    dot(*corner, *normal) <= plane + 1e-4,
                    "{kind:?} is not convex"
                );
            }
            // Counter-clockwise seen from outside.
            let turn = crate::solids::cross(
                subtract(solid.corners[face[1]], solid.corners[face[0]]),
                subtract(solid.corners[face[2]], solid.corners[face[1]]),
            );
            assert!(
                dot(turn, *normal) > 0.0,
                "{kind:?} face {face:?} winds clockwise"
            );
        }
    }
}

#[test]
fn printed_numbers_are_each_used_once_and_opposite_faces_add_up() {
    for kind in DieKind::ALL {
        let solid = Solid::of(kind);
        let mut labels = solid.labels.clone();
        labels.sort_unstable();
        let lowest = solid.lowest_label();
        let expected: Vec<u8> = (lowest..lowest + kind.sides() as u8).collect();
        assert_eq!(labels, expected, "{kind:?}");
        for (face, across) in solid.opposite.iter().enumerate() {
            assert_eq!(solid.opposite[*across], face);
            assert_eq!(
                solid.labels[face] + solid.labels[*across],
                solid.opposite_sum()
            );
        }
    }
}

#[test]
fn printed_text_follows_real_dice() {
    assert_eq!(label_text(DieKind::D10, 10), "0");
    assert_eq!(label_text(DieKind::Percentile, 0), "00");
    assert_eq!(label_text(DieKind::Percentile, 7), "70");
    assert_eq!(label_text(DieKind::D20, 20), "20");
}

#[test]
fn a_die_turned_upright_reads_its_top_face() {
    let solid = Solid::of(DieKind::D6);
    let identity = [0.0, 0.0, 0.0, 1.0];
    let up_face = solid
        .normals
        .iter()
        .position(|normal| normal[1] > 0.99)
        .unwrap();
    assert_eq!(solid.reading_index(identity), up_face);
    assert!((solid.flatness(identity) - 1.0).abs() < 1e-5);
}
