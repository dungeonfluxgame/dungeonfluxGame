//! Stand-in bodies for figures without art: a figure without a picture (`sprites`) gets a simple
//! body (a cylinder with a head and a nose toward its heading), as tall as its size
//! (`FigureHeights`: Small 1 m, Medium 1.75 m, Large 2.8 m, ...). A prone figure lies down; an
//! unconscious or dying one lies greyed; a dead one lies dark. The ground under every figure is
//! its smoke (`bases`; owner request 2026-12-08 replaced the side-coloured discs). Shading is
//! baked into the vertex colours from one light. Kept free of the GPU, so the shapes are tested
//! natively.
use std::collections::BTreeMap;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::sync::OnceLock;

use serde::Deserialize;

use crate::wire::{CreatureSize, Side};

/// One vertex: position then colour, seven floats (the overlay's vertex layout).
pub type Vertex = [f32; 7];

/// How a figure stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pose {
    Standing,
    Prone,
    /// Unconscious or dying.
    Down,
    Dead,
}

/// One figure to draw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Figure {
    /// The middle of its base on the floor, in metres.
    pub base: [f32; 3],
    /// Radians about the vertical; 0 faces +Z.
    pub heading: f32,
    pub size: CreatureSize,
    pub side: Side,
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
/// A stand-in's feet stand this high over the floor, level with the pictures' and models'.
const BASE_HEIGHT_M: f32 = crate::sprites::FEET_LIFT_M;
const HERO_BODY: [f32; 3] = [0.33, 0.52, 0.92];
const ENEMY_BODY: [f32; 3] = [0.86, 0.3, 0.24];
const DOWN_BODY: [f32; 3] = [0.56, 0.56, 0.58];
const DEAD_BODY: [f32; 3] = [0.17, 0.16, 0.16];
const NOSE: [f32; 3] = [0.95, 0.9, 0.8];

/// The one table of how tall figures stand, in metres, on the scans' metric scale
/// (`assets/battle/data/heights.json`, planning/battle-models.md "Scale"): every figure kind (a
/// rigged model, a picture, a stand-in) stands at its species' height when it has one, else at
/// its size's.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FigureHeights {
    /// Where the heights come from.
    pub source: String,
    /// A creature of each size with no species of its own.
    pub sizes: SizeHeights,
    /// Each species' figure height by its size's key (`medium`, `small`), for the sizes the
    /// species may be.
    pub species: BTreeMap<String, BTreeMap<String, SpeciesHeight>>,
}

/// The height of a creature of each size, in metres (`FigureHeights::sizes`).
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SizeHeights {
    pub tiny: f32,
    pub small: f32,
    pub medium: f32,
    pub large: f32,
    pub huge: f32,
    pub gargantuan: f32,
}

/// One species at one size: the height its figures stand at and the rules' range it lies in.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeciesHeight {
    pub height_m: f32,
    /// The species' height at this size in feet, lowest and highest (SRD 5.2.1 species' Size).
    pub range_ft: [f32; 2],
}

/// The heights table, built into the page and the host so a figure never changes height while
/// a file loads.
const HEIGHTS_JSON: &str = include_str!("../../../assets/battle/data/heights.json");

/// The figure heights (`assets/battle/data/heights.json`), read once. The file is built in, and a
/// test reads it, so it always parses.
pub fn heights() -> &'static FigureHeights {
    static HEIGHTS: OnceLock<FigureHeights> = OnceLock::new();
    HEIGHTS.get_or_init(|| {
        serde_json::from_str(HEIGHTS_JSON).expect("the built-in heights table reads (a test)")
    })
}

impl FigureHeights {
    /// How tall a creature of `size` with no species of its own stands, in metres.
    pub fn size_m(&self, size: CreatureSize) -> f32 {
        let sizes = &self.sizes;
        match size {
            CreatureSize::Tiny => sizes.tiny,
            CreatureSize::Small => sizes.small,
            CreatureSize::Medium => sizes.medium,
            CreatureSize::Large => sizes.large,
            CreatureSize::Huge => sizes.huge,
            CreatureSize::Gargantuan => sizes.gargantuan,
        }
    }

    /// How tall a `species` creature of `size` stands, in metres; `None` when the table does not
    /// give that species at that size.
    pub fn species_m(&self, species: &str, size: CreatureSize) -> Option<f32> {
        self.species
            .get(species)?
            .get(size.key())
            .map(|entry| entry.height_m)
    }
}

/// How tall a figure of `size` with no species of its own stands, in metres (`heights`).
pub fn height_m(size: CreatureSize) -> f32 {
    heights().size_m(size)
}

/// A sprite's or stand-in's name plate points this far above its top, in metres.
const LABEL_ABOVE_TOP_M: f32 = 0.05;
/// A model's name plate points this far above its crown, in metres.
const LABEL_ABOVE_CROWN_M: f32 = 0.05;

/// Where the name plate of a figure drawn as its picture (a sprite or stand-in) standing at `base`
/// points: just over its top, `size` tall standing, low when fallen. The plate's own gap above the
/// point is in pixels (`hud`), never metres.
pub fn label_over_top(base: [f32; 3], size: CreatureSize, pose: Pose) -> [f32; 3] {
    let top = match pose {
        Pose::Standing => height_m(size),
        _ => height_m(size) * 0.3,
    };
    [base[0], base[1] + top + LABEL_ABOVE_TOP_M, base[2]]
}

/// Where the name plate of a figure drawn as its model points: just over its crown, which stands
/// `crown_over_head_m` over its posed head bone `head` (`animator::Footing::crown`, scaled), so it
/// follows the head as it crouches or falls and never depends on where its base is.
pub fn label_over_head(head: [f32; 3], crown_over_head_m: f32) -> [f32; 3] {
    [
        head[0],
        head[1] + crown_over_head_m + LABEL_ABOVE_CROWN_M,
        head[2],
    ]
}

/// A model may stand this much taller than its size's top (metres) and keep its plate over its
/// own crown; a crown read higher still is taken as a misreading.
const MODEL_TALLER_M: f32 = 0.35;

/// Where a modelled figure's name plate points: its model's point `plate` (just over its crown,
/// [`label_over_head`]), never more than [`MODEL_TALLER_M`] over its size's point `by_size`
/// ([`label_over_top`]), so a crown read too high never floats the plate while a model taller
/// than its size never has its plate pulled down onto its own head.
pub fn modelled_label(plate: [f32; 3], by_size: [f32; 3]) -> [f32; 3] {
    [
        plate[0],
        plate[1].min(by_size[1] + MODEL_TALLER_M),
        plate[2],
    ]
}

/// The figure's stand-in body, appended to `out`; nothing for a figure with a picture.
pub fn add_figure(out: &mut Vec<Vertex>, figure: &Figure) {
    let height = height_m(figure.size);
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
    if !figure.body {
        return;
    }
    let body_radius = height * 0.13;
    let head_radius = height * 0.12;
    let lying = figure.pose != Pose::Standing;
    // A standing body rises from its feet; a lying one lies along its heading.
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
