use crate::figures::{Pose, height_m};
use crate::sprites::{Facing, Sprite, SpriteVertex, add_sprite, screen_right};
use crate::status::PictureLook;
use crate::wire::{CreatureSize, Side};

/// The camera south of the figure, looking north (+Z away from it): screen right is -X.
const EYE: [f32; 3] = [0.0, 6.0, -10.0];

fn sprite(heading: f32, faces: Facing, pose: Pose) -> Sprite {
    Sprite {
        base: [0.0, 1.0, 0.0],
        heading,
        size: CreatureSize::Medium,
        side: Side::Heroes,
        pose,
        layer: 3,
        faces,
        silhouette: false,
        flash: 0.0,
        flash_family: 0,
        look: PictureLook::PLAIN,
        bob_ms: 0.0,
    }
}

fn drawn(sprite: &Sprite) -> Vec<SpriteVertex> {
    let mut out = Vec::new();
    add_sprite(&mut out, sprite, EYE, 2.0 / 3.0);
    assert_eq!(out.len(), 6, "a sprite is two triangles");
    out
}

/// The u of the picture's left edge on screen (the vertex furthest screen-left).
fn left_u(vertices: &[SpriteVertex]) -> f32 {
    let right = screen_right([0.0, 1.0, 0.0], EYE);
    vertices
        .iter()
        .min_by(|a, b| {
            let along = |v: &SpriteVertex| v[0] * right[0] + v[2] * right[2];
            along(a).total_cmp(&along(b))
        })
        .map(|vertex| vertex[3])
        .unwrap_or(f32::NAN)
}

#[test]
fn a_standing_sprite_stands_on_its_base_as_tall_as_its_size_facing_the_camera() {
    let vertices = drawn(&sprite(0.0, Facing::Front, Pose::Standing));
    let low = vertices.iter().map(|v| v[1]).fold(f32::MAX, f32::min);
    let high = vertices.iter().map(|v| v[1]).fold(f32::MIN, f32::max);
    assert!(
        (low - 1.07).abs() < 1e-3,
        "its feet stand on the base's top, at {low}"
    );
    assert!((high - low - height_m(CreatureSize::Medium)).abs() < 1e-3);
    // Every vertex lies in the plane through the base square to the camera.
    let right = screen_right([0.0, 1.0, 0.0], EYE);
    for vertex in &vertices {
        let across = vertex[0] * right[2] - vertex[2] * right[0];
        assert!(across.abs() < 1e-4);
        assert_eq!(vertex[5], 3.0, "it draws its own layer");
    }
}

#[test]
fn a_picture_is_flipped_to_face_the_way_its_figure_faces() {
    // Screen right is -X here, so heading -X (-pi/2) looks right on screen.
    let looks_right = -std::f32::consts::FRAC_PI_2;
    let looks_left = std::f32::consts::FRAC_PI_2;
    assert_eq!(
        left_u(&drawn(&sprite(looks_right, Facing::Right, Pose::Standing))),
        0.0
    );
    assert_eq!(
        left_u(&drawn(&sprite(looks_left, Facing::Right, Pose::Standing))),
        1.0
    );
    assert_eq!(
        left_u(&drawn(&sprite(looks_right, Facing::Left, Pose::Standing))),
        1.0
    );
    assert_eq!(
        left_u(&drawn(&sprite(looks_left, Facing::Front, Pose::Standing))),
        0.0
    );
}

#[test]
fn a_fallen_sprite_lies_flat_and_dimmed_and_a_hit_one_flashes() {
    let lying = drawn(&sprite(0.0, Facing::Front, Pose::Down));
    for vertex in &lying {
        assert!((vertex[1] - 1.09).abs() < 1e-3, "it lies on the base");
        assert!(vertex[6] < 1.0, "a downed figure is dimmed");
    }
    let mut hit = sprite(0.0, Facing::Front, Pose::Standing);
    hit.flash = 0.8;
    assert!(drawn(&hit).iter().all(|vertex| vertex[9] == 0.8));
}

#[test]
fn a_standing_sprite_bobs_a_little_and_a_silhouette_wears_its_sides_colour() {
    let still = drawn(&sprite(0.0, Facing::Front, Pose::Standing));
    let mut bobbing = sprite(0.0, Facing::Front, Pose::Standing);
    bobbing.bob_ms = 600.0;
    let moved = drawn(&bobbing)[0][1] - still[0][1];
    assert!(moved > 0.0 && moved < 0.05, "a bob of {moved} m");
    let mut silhouette = sprite(0.0, Facing::Front, Pose::Standing);
    silhouette.silhouette = true;
    silhouette.side = Side::Enemies;
    let tint = drawn(&silhouette)[0];
    assert!(tint[6] > tint[8], "an enemy silhouette is drawn red");
    assert_eq!(
        tint[5], 1027.0,
        "a stand-in's layer carries the rim-light flag"
    );
    assert_eq!(
        drawn(&sprite(0.0, Facing::Front, Pose::Standing))[0][5],
        3.0
    );
}

#[test]
fn a_small_creature_stands_a_little_shorter_than_a_medium_one_not_a_speck() {
    let tall = |size| {
        let mut figure = sprite(0.0, Facing::Front, Pose::Standing);
        figure.size = size;
        let vertices = drawn(&figure);
        let low = vertices.iter().map(|v| v[1]).fold(f32::MAX, f32::min);
        vertices.iter().map(|v| v[1]).fold(f32::MIN, f32::max) - low
    };
    let (small, medium) = (tall(CreatureSize::Small), tall(CreatureSize::Medium));
    assert!(
        small < medium && small >= medium * 0.75,
        "small {small} m, medium {medium} m"
    );
    assert!(tall(CreatureSize::Tiny) >= medium * 0.5);
}
