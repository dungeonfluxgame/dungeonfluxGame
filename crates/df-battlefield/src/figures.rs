//! The miniatures' bases, and stand-in bodies for figures without art: one figure per combatant on
//! its square. A figure is a round base in its side's colour (the active one's rim brighter); a
//! figure without a picture (`sprites`) also gets a simple body (a cylinder with a head and a nose
//! toward its heading), as tall as its size (Small 0.9 m, Medium 1.7 m, Large 2.6 m, ...) with a
//! base covering its space. A prone
//! figure lies down; an unconscious or dying one lies greyed; a dead one lies dark with a cross on
//! its base. Shading is baked into the vertex colours from one light. Kept free of the GPU, so
//! the shapes are tested natively.
use std::f32::consts::{FRAC_PI_2, TAU};

use crate::wire::{CreatureSize, Side};

/// One vertex: position then colour, seven floats (the overlay's vertex layout).
pub type Vertex = [f32; 7];

/// How a figure stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pose {
    Standing,
    Prone,
    /// Unconscious or dying.
    Down,
    Dead,
}

/// One figure to draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Figure {
    /// The middle of its base on the floor, in metres.
    pub base: [f32; 3],
    /// Radians about the vertical; 0 faces +Z.
    pub heading: f32,
    pub size: CreatureSize,
    pub side: Side,
    pub active: bool,
    pub pose: Pose,
    /// Whether it gets the stand-in body: false when its picture stands on the base instead.
    pub body: bool,
}

/// The light's direction (toward it), normalised.
const LIGHT: [f32; 3] = [0.38, 0.84, 0.38];
const AMBIENT: f32 = 0.42;
/// Segments round a cylinder or sphere.
const SEGMENTS: u32 = 18;
const SPHERE_RINGS: u32 = 8;
/// The base's height and its radius as a share of the space's half side.
const BASE_HEIGHT_M: f32 = 0.07;
const BASE_SHARE: f32 = 0.86;
/// The rim's width as a share of the base radius.
const RIM_SHARE: f32 = 0.12;
const HERO_BODY: [f32; 3] = [0.33, 0.52, 0.92];
const ENEMY_BODY: [f32; 3] = [0.86, 0.3, 0.24];
const HERO_BASE: [f32; 3] = [0.16, 0.34, 0.78];
const ENEMY_BASE: [f32; 3] = [0.7, 0.16, 0.12];
const DOWN_BODY: [f32; 3] = [0.56, 0.56, 0.58];
const DEAD_BODY: [f32; 3] = [0.17, 0.16, 0.16];
const NOSE: [f32; 3] = [0.95, 0.9, 0.8];
const CROSS: [f32; 3] = [0.92, 0.9, 0.86];
/// How much brighter the active figure's rim is.
const ACTIVE_RIM_GAIN: f32 = 1.9;

/// How tall a figure of `size` stands, in metres: a miniature's scale, so a Small or Tiny
/// creature stands a little shorter than a Medium one and still reads on its base.
pub fn height_m(size: CreatureSize) -> f32 {
    match size {
        CreatureSize::Tiny => 1.0,
        CreatureSize::Small => 1.35,
        CreatureSize::Medium => 1.7,
        CreatureSize::Large => 2.6,
        CreatureSize::Huge => 3.6,
        CreatureSize::Gargantuan => 4.8,
    }
}

/// The figure's triangles, appended to `out`, on squares `square_m` wide.
pub fn add_figure(out: &mut Vec<Vertex>, figure: &Figure, square_m: f32) {
    let height = height_m(figure.size);
    let base_radius = f32::from(figure.size.squares()) * square_m * 0.5 * BASE_SHARE;
    let (base_colour, rim_colour) = match figure.side {
        Side::Heroes => (HERO_BASE, HERO_BODY),
        Side::Enemies => (ENEMY_BASE, ENEMY_BODY),
    };
    let rim_colour = if figure.active {
        rim_colour.map(|channel| (channel * ACTIVE_RIM_GAIN).min(1.0))
    } else {
        base_colour
    };
    let body_colour = match (figure.pose, figure.side) {
        (Pose::Dead, _) => DEAD_BODY,
        (Pose::Down, _) => DOWN_BODY,
        (_, Side::Heroes) => HERO_BODY,
        (_, Side::Enemies) => ENEMY_BODY,
    };
    let place = Placement {
        origin: figure.base,
        heading: figure.heading,
    };
    // The base: a short cylinder, its rim a ring round the top.
    cylinder(
        out,
        &place,
        [0.0, 0.0, 0.0],
        base_radius,
        BASE_HEIGHT_M,
        base_colour,
        false,
    );
    ring(
        out,
        &place,
        BASE_HEIGHT_M + 0.002,
        base_radius * (1.0 - RIM_SHARE),
        base_radius,
        rim_colour,
    );
    if figure.pose == Pose::Dead {
        let arm = base_radius * 0.7;
        let width = base_radius * 0.12;
        for angle in [FRAC_PI_2 * 0.5, -FRAC_PI_2 * 0.5] {
            flat_bar(out, &place, BASE_HEIGHT_M + 0.004, angle, arm, width, CROSS);
        }
    }
    if !figure.body {
        return;
    }
    let body_radius = height * 0.13;
    let head_radius = height * 0.12;
    let lying = figure.pose != Pose::Standing;
    // A standing body rises from the base; a lying one lies along its heading on the base.
    let body = Body {
        lying,
        floor: BASE_HEIGHT_M + if lying { body_radius } else { 0.0 },
        back: if lying { -height * 0.45 } else { 0.0 },
    };
    let trunk = height - 2.0 * head_radius;
    body.cylinder(out, &place, body_radius, trunk, body_colour);
    let head_at = trunk + head_radius;
    body.sphere(out, &place, head_at, 0.0, head_radius, body_colour);
    body.sphere(
        out,
        &place,
        head_at,
        head_radius * 0.95,
        head_radius * 0.35,
        if lying { body_colour } else { NOSE },
    );
}

/// Where a figure stands and faces.
struct Placement {
    origin: [f32; 3],
    heading: f32,
}

impl Placement {
    /// A local point (x right, y up, z forward) in the world.
    fn point(&self, local: [f32; 3]) -> [f32; 3] {
        let (sin, cos) = self.heading.sin_cos();
        [
            self.origin[0] + local[0] * cos + local[2] * sin,
            self.origin[1] + local[1],
            self.origin[2] - local[0] * sin + local[2] * cos,
        ]
    }

    /// A local direction in the world.
    fn direction(&self, local: [f32; 3]) -> [f32; 3] {
        let (sin, cos) = self.heading.sin_cos();
        [
            local[0] * cos + local[2] * sin,
            local[1],
            -local[0] * sin + local[2] * cos,
        ]
    }

    fn vertex(&self, local: [f32; 3], normal: [f32; 3], colour: [f32; 3]) -> Vertex {
        let [x, y, z] = self.point(local);
        let [r, g, b] = shade(colour, self.direction(normal));
        [x, y, z, r, g, b, 1.0]
    }
}

/// A figure's body: standing, its axis rises from `floor`; lying, it runs forward from `back`
/// at `floor` (its axis's height).
struct Body {
    lying: bool,
    floor: f32,
    back: f32,
}

impl Body {
    /// A point `up` along the body's axis and `out` from it (x right, y up of a standing body).
    fn local(&self, up: f32, out: [f32; 2]) -> [f32; 3] {
        if self.lying {
            [out[0], self.floor + out[1], self.back + up]
        } else {
            [out[0], self.floor + up, out[1]]
        }
    }

    fn normal(&self, along: f32, out: [f32; 2]) -> [f32; 3] {
        if self.lying {
            [out[0], out[1], along]
        } else {
            [out[0], along, out[1]]
        }
    }

    fn cylinder(
        &self,
        triangles: &mut Vec<Vertex>,
        place: &Placement,
        radius: f32,
        length: f32,
        colour: [f32; 3],
    ) {
        for step in 0..SEGMENTS {
            let (a, b) = (around(step), around(step + 1));
            let ring = |angle: [f32; 2]| [angle[0] * radius, angle[1] * radius];
            let side = |up: f32, angle: [f32; 2]| {
                place.vertex(self.local(up, ring(angle)), self.normal(0.0, angle), colour)
            };
            triangles.extend([side(0.0, a), side(length, a), side(length, b)]);
            triangles.extend([side(0.0, a), side(length, b), side(0.0, b)]);
            let end = |up: f32, along: f32, angle: [f32; 2]| {
                place.vertex(
                    self.local(up, ring(angle)),
                    self.normal(along, [0.0, 0.0]),
                    colour,
                )
            };
            let middle = |up: f32, along: f32| {
                place.vertex(
                    self.local(up, [0.0, 0.0]),
                    self.normal(along, [0.0, 0.0]),
                    colour,
                )
            };
            triangles.extend([
                middle(length, 1.0),
                end(length, 1.0, a),
                end(length, 1.0, b),
            ]);
            triangles.extend([middle(0.0, -1.0), end(0.0, -1.0, a), end(0.0, -1.0, b)]);
        }
    }

    /// A sphere of `radius` at `up` along the axis and `forward` toward the heading.
    fn sphere(
        &self,
        triangles: &mut Vec<Vertex>,
        place: &Placement,
        up: f32,
        forward: f32,
        radius: f32,
        colour: [f32; 3],
    ) {
        // A standing figure's forward is +z; a lying one's (face up) is +y.
        let centre = if self.lying {
            [0.0, self.floor + forward, self.back + up]
        } else {
            [0.0, self.floor + up, forward]
        };
        sphere(triangles, place, centre, radius, colour);
    }
}

/// The unit direction `step` of `SEGMENTS` round a circle, as (x, z).
fn around(step: u32) -> [f32; 2] {
    let angle = step as f32 / SEGMENTS as f32 * TAU;
    [angle.cos(), angle.sin()]
}

/// An upright cylinder at local `bottom`, with or without its bottom face.
fn cylinder(
    out: &mut Vec<Vertex>,
    place: &Placement,
    bottom: [f32; 3],
    radius: f32,
    height: f32,
    colour: [f32; 3],
    underside: bool,
) {
    let at = |angle: [f32; 2], up: f32| {
        [
            bottom[0] + angle[0] * radius,
            bottom[1] + up,
            bottom[2] + angle[1] * radius,
        ]
    };
    let top_middle = place.vertex(
        [bottom[0], bottom[1] + height, bottom[2]],
        [0.0, 1.0, 0.0],
        colour,
    );
    for step in 0..SEGMENTS {
        let (a, b) = (around(step), around(step + 1));
        let side = |angle: [f32; 2], up: f32| {
            place.vertex(at(angle, up), [angle[0], 0.0, angle[1]], colour)
        };
        out.extend([side(a, 0.0), side(a, height), side(b, height)]);
        out.extend([side(a, 0.0), side(b, height), side(b, 0.0)]);
        let top = |angle: [f32; 2]| place.vertex(at(angle, height), [0.0, 1.0, 0.0], colour);
        out.extend([top_middle, top(a), top(b)]);
        if underside {
            let bottom_point =
                |angle: [f32; 2]| place.vertex(at(angle, 0.0), [0.0, -1.0, 0.0], colour);
            out.extend([
                place.vertex(bottom, [0.0, -1.0, 0.0], colour),
                bottom_point(a),
                bottom_point(b),
            ]);
        }
    }
}

/// A flat ring at local height `y` from `inner` to `outer` metres.
fn ring(
    out: &mut Vec<Vertex>,
    place: &Placement,
    y: f32,
    inner: f32,
    outer: f32,
    colour: [f32; 3],
) {
    for step in 0..SEGMENTS {
        let (a, b) = (around(step), around(step + 1));
        let point = |angle: [f32; 2], radius: f32| {
            place.vertex(
                [angle[0] * radius, y, angle[1] * radius],
                [0.0, 1.0, 0.0],
                colour,
            )
        };
        out.extend([point(a, inner), point(a, outer), point(b, outer)]);
        out.extend([point(a, inner), point(b, outer), point(b, inner)]);
    }
}

/// A flat bar at local height `y` through the middle, at `angle` from the heading, `length` each
/// way and `width` wide.
fn flat_bar(
    out: &mut Vec<Vertex>,
    place: &Placement,
    y: f32,
    angle: f32,
    length: f32,
    width: f32,
    colour: [f32; 3],
) {
    let (sin, cos) = angle.sin_cos();
    let (along, across) = ([sin, cos], [cos, -sin]);
    let corner = |a: f32, b: f32| {
        place.vertex(
            [
                along[0] * a + across[0] * b,
                y,
                along[1] * a + across[1] * b,
            ],
            [0.0, 1.0, 0.0],
            colour,
        )
    };
    let half = width * 0.5;
    let (p, q, r, s) = (
        corner(-length, -half),
        corner(length, -half),
        corner(length, half),
        corner(-length, half),
    );
    out.extend([p, q, r, p, r, s]);
}

/// A sphere at local `centre`.
fn sphere(
    out: &mut Vec<Vertex>,
    place: &Placement,
    centre: [f32; 3],
    radius: f32,
    colour: [f32; 3],
) {
    let point = |ring: u32, step: u32| {
        let latitude = ring as f32 / SPHERE_RINGS as f32 * std::f32::consts::PI - FRAC_PI_2;
        let (sin_lat, cos_lat) = latitude.sin_cos();
        let [x, z] = around(step);
        let normal = [x * cos_lat, sin_lat, z * cos_lat];
        place.vertex(
            [
                centre[0] + normal[0] * radius,
                centre[1] + normal[1] * radius,
                centre[2] + normal[2] * radius,
            ],
            normal,
            colour,
        )
    };
    for ring in 0..SPHERE_RINGS {
        for step in 0..SEGMENTS {
            let (a, b, c, d) = (
                point(ring, step),
                point(ring + 1, step),
                point(ring + 1, step + 1),
                point(ring, step + 1),
            );
            out.extend([a, b, c, a, c, d]);
        }
    }
}

/// `colour` lit from `LIGHT` on a surface facing `normal`.
fn shade(colour: [f32; 3], normal: [f32; 3]) -> [f32; 3] {
    let length = normal.iter().map(|value| value * value).sum::<f32>().sqrt();
    let facing = if length > 0.0 {
        (normal[0] * LIGHT[0] + normal[1] * LIGHT[1] + normal[2] * LIGHT[2]) / length
    } else {
        1.0
    };
    let light = AMBIENT + (1.0 - AMBIENT) * facing.max(0.0);
    colour.map(|channel| (channel * light).min(1.0))
}
