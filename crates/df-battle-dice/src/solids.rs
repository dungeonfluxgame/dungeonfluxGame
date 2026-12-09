//! The shapes of the dice: each kind's corners and faces in the die's own frame (y up, centred on
//! its middle), with its printed numbers before any throw. The server's physics and the page's
//! drawing share these, so the face the physics reads as up is the face the page draws up.
//!
//! A d4 shows its number at its top corner, so its numbers sit on corners; every other die shows
//! the number of its top face. Opposite faces of a die always add up to the same number
//! ([`Solid::opposite_sum`]), as on real dice.

use std::sync::OnceLock;

use crate::wire::DieKind;

/// The golden ratio, for the d12's and d20's corners.
const PHI: f32 = 1.618_034;
/// Height of a d10's ring corners above and below its middle, as a share of its ring radius. The
/// apex height follows from it, so each kite is flat.
const D10_RING_SHARE: f32 = 0.105;
/// Two corners closer than this to a face's plane, as a share of the die's radius, lie on it.
const ON_FACE_SHARE: f32 = 1e-3;

/// One kind of die's shape, scaled so its farthest corner is 1 from its middle.
#[derive(Debug, Clone, PartialEq)]
pub struct Solid {
    pub kind: DieKind,
    pub corners: Vec<[f32; 3]>,
    /// Each face's corners, counter-clockwise seen from outside.
    pub faces: Vec<Vec<usize>>,
    /// Each face's outward unit normal.
    pub normals: Vec<[f32; 3]>,
    /// The face opposite each face (its normal reversed). Empty for a d4, which has none.
    pub opposite: Vec<usize>,
    /// The number printed on each face (each corner for a d4) before a throw relabels them.
    pub labels: Vec<u8>,
}

impl Solid {
    /// The shape of `kind`.
    pub fn of(kind: DieKind) -> Self {
        Self::cached(kind).clone()
    }

    /// Borrowed cached shape of `kind`, built once per process to avoid recomputing convex hulls.
    pub(crate) fn cached(kind: DieKind) -> &'static Self {
        static SOLIDS: OnceLock<[Solid; 7]> = OnceLock::new();
        let all = SOLIDS.get_or_init(|| DieKind::ALL.map(Self::build));
        let index = match kind {
            DieKind::D4 => 0,
            DieKind::D6 => 1,
            DieKind::D8 => 2,
            DieKind::D10 => 3,
            DieKind::D12 => 4,
            DieKind::D20 => 5,
            DieKind::Percentile => 6,
        };
        &all[index]
    }

    fn build(kind: DieKind) -> Self {
        let corners = match kind {
            DieKind::D4 => tetrahedron(),
            DieKind::D6 => cube(),
            DieKind::D8 => octahedron(),
            DieKind::D10 | DieKind::Percentile => trapezohedron(),
            DieKind::D12 => dodecahedron(),
            DieKind::D20 => icosahedron(),
        };
        let corners: Vec<[f32; 3]> = {
            let farthest = corners
                .iter()
                .map(|corner| length(*corner))
                .fold(0.0, f32::max);
            corners
                .iter()
                .map(|corner| scale(*corner, 1.0 / farthest))
                .collect()
        };
        let normals = hull_normals(&corners);
        let faces: Vec<Vec<usize>> = normals
            .iter()
            .map(|normal| face_corners(&corners, *normal))
            .collect();
        let opposite = if kind == DieKind::D4 {
            Vec::new()
        } else {
            normals
                .iter()
                .map(|normal| nearest_normal(&normals, scale(*normal, -1.0)))
                .collect()
        };
        let mut solid = Self {
            kind,
            corners,
            faces,
            normals,
            opposite,
            labels: Vec::new(),
        };
        solid.labels = solid.printed_labels();
        solid
    }

    /// What opposite faces add up to: the highest number plus the lowest.
    pub fn opposite_sum(&self) -> u8 {
        match self.kind {
            DieKind::Percentile => 9,
            kind => u8::try_from(kind.sides())
                .unwrap_or(u8::MAX)
                .saturating_add(1),
        }
    }

    /// The lowest number on the die (0 on the percentile die, whose 0 reads 00).
    pub fn lowest_label(&self) -> u8 {
        match self.kind {
            DieKind::Percentile => 0,
            _ => 1,
        }
    }

    /// The face (the corner, for a d4) whose number reads when the die rests turned by
    /// `rotation` (a unit quaternion `[x, y, z, w]`).
    pub fn reading_index(&self, rotation: [f32; 4]) -> usize {
        if self.kind == DieKind::D4 {
            // The corner on no side of the face it rests on.
            let resting = self
                .normals
                .iter()
                .enumerate()
                .map(|(index, normal)| (index, rotate(rotation, *normal)[1]))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map_or(0, |(index, _)| index);
            return (0..self.corners.len())
                .find(|corner| !self.faces[resting].contains(corner))
                .unwrap_or(0);
        }
        self.normals
            .iter()
            .enumerate()
            .map(|(index, normal)| (index, rotate(rotation, *normal)[1]))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(0, |(index, _)| index)
    }

    /// How flat the die rests turned by `rotation`: the cosine of the angle between its reading
    /// face's normal (for a d4, the face it rests on, reversed) and straight up.
    pub fn flatness(&self, rotation: [f32; 4]) -> f32 {
        let ups = self
            .normals
            .iter()
            .map(|normal| rotate(rotation, *normal)[1]);
        if self.kind == DieKind::D4 {
            -ups.fold(f32::INFINITY, f32::min)
        } else {
            ups.fold(f32::NEG_INFINITY, f32::max)
        }
    }

    /// The numbers before a throw: opposite faces in pairs adding up to [`Self::opposite_sum`];
    /// a d4's corners 1 to 4.
    fn printed_labels(&self) -> Vec<u8> {
        if self.kind == DieKind::D4 {
            return (1..=4).collect();
        }
        let mut labels = vec![0_u8; self.faces.len()];
        let mut assigned = vec![false; self.faces.len()];
        let mut next = self.lowest_label();
        for face in 0..self.faces.len() {
            if assigned[face] {
                continue;
            }
            let across = self.opposite[face];
            labels[face] = next;
            labels[across] = self.opposite_sum() - next;
            assigned[face] = true;
            assigned[across] = true;
            next += 1;
        }
        labels
    }
}

/// The text printed for `label` on a die of `kind`: a d10 prints its 10 as 0, the percentile die
/// prints tens (00 to 90).
pub fn label_text(kind: DieKind, label: u8) -> String {
    match kind {
        DieKind::D10 if label == 10 => "0".to_owned(),
        DieKind::Percentile => format!("{}0", label),
        _ => label.to_string(),
    }
}

/// Whether `label` would read as another number upside down (6 and 9), so it gets a mark.
pub fn needs_underline(kind: DieKind, label: u8) -> bool {
    matches!(
        kind,
        DieKind::D8 | DieKind::D10 | DieKind::D12 | DieKind::D20
    ) && matches!(label, 6 | 9)
}

fn tetrahedron() -> Vec<[f32; 3]> {
    vec![
        [1.0, 1.0, 1.0],
        [1.0, -1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, -1.0, 1.0],
    ]
}

fn cube() -> Vec<[f32; 3]> {
    signs().collect()
}

fn octahedron() -> Vec<[f32; 3]> {
    vec![
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
    ]
}

/// A pentagonal trapezohedron: two apexes and two rings of five corners turned 36 degrees apart.
fn trapezohedron() -> Vec<[f32; 3]> {
    let ring = D10_RING_SHARE;
    let cos36 = 36_f32.to_radians().cos();
    let apex = ring * (1.0 + cos36) / (1.0 - cos36);
    let mut corners = vec![[0.0, apex, 0.0], [0.0, -apex, 0.0]];
    for step in 0..10 {
        let radians = (36.0 * step as f32).to_radians();
        let height = if step % 2 == 0 { ring } else { -ring };
        corners.push([radians.cos(), height, radians.sin()]);
    }
    corners
}

fn dodecahedron() -> Vec<[f32; 3]> {
    let small = 1.0 / PHI;
    signs().chain(cyclic([0.0, small, PHI])).collect()
}

fn icosahedron() -> Vec<[f32; 3]> {
    cyclic([0.0, 1.0, PHI]).collect()
}

/// The eight corners (+-1, +-1, +-1).
fn signs() -> impl Iterator<Item = [f32; 3]> {
    (0..8).map(|bits| {
        let sign = |bit: u32| if bits & (1 << bit) == 0 { -1.0 } else { 1.0 };
        [sign(0), sign(1), sign(2)]
    })
}

/// (0, +-a, +-b) and its two cyclic turns: twelve points for `[0, a, b]`.
fn cyclic([_, a, b]: [f32; 3]) -> impl Iterator<Item = [f32; 3]> {
    (0..12).map(move |index| {
        let (turn, bits) = (index / 4, index % 4);
        let first = if bits & 1 == 0 { -a } else { a };
        let second = if bits & 2 == 0 { -b } else { b };
        match turn {
            0 => [0.0, first, second],
            1 => [first, second, 0.0],
            _ => [second, 0.0, first],
        }
    })
}

/// The outward normals of the convex hull of `corners`: every plane through three corners with
/// all corners on or behind it, each once.
fn hull_normals(corners: &[[f32; 3]]) -> Vec<[f32; 3]> {
    let mut normals: Vec<[f32; 3]> = Vec::new();
    for a in 0..corners.len() {
        for b in a + 1..corners.len() {
            for c in b + 1..corners.len() {
                let normal = cross(
                    subtract(corners[b], corners[a]),
                    subtract(corners[c], corners[a]),
                );
                if length(normal) < ON_FACE_SHARE {
                    continue;
                }
                let normal = normalized(normal);
                let plane = dot(corners[a], normal);
                let side = |corner: &[f32; 3]| dot(*corner, normal) - plane;
                let normal = if corners.iter().all(|corner| side(corner) < ON_FACE_SHARE) {
                    normal
                } else if corners.iter().all(|corner| side(corner) > -ON_FACE_SHARE) {
                    scale(normal, -1.0)
                } else {
                    continue;
                };
                if !normals
                    .iter()
                    .any(|seen| dot(*seen, normal) > 1.0 - ON_FACE_SHARE)
                {
                    normals.push(normal);
                }
            }
        }
    }
    normals
}

/// The corners farthest along `normal`, counter-clockwise around it seen from outside.
fn face_corners(corners: &[[f32; 3]], normal: [f32; 3]) -> Vec<usize> {
    let farthest = corners
        .iter()
        .map(|corner| dot(*corner, normal))
        .fold(f32::NEG_INFINITY, f32::max);
    let mut on: Vec<usize> = (0..corners.len())
        .filter(|index| farthest - dot(corners[*index], normal) < ON_FACE_SHARE)
        .collect();
    let count = on.len().max(1) as f32;
    let middle = on.iter().fold([0.0; 3], |sum, index| {
        add(sum, scale(corners[*index], 1.0 / count))
    });
    let across = normalized(subtract(corners[on[0]], middle));
    let along = cross(normal, across);
    let angle = |index: &usize| {
        let offset = subtract(corners[*index], middle);
        dot(offset, along).atan2(dot(offset, across))
    };
    on.sort_by(|a, b| angle(a).total_cmp(&angle(b)));
    on
}

fn nearest_normal(normals: &[[f32; 3]], direction: [f32; 3]) -> usize {
    (0..normals.len())
        .max_by(|a, b| dot(normals[*a], direction).total_cmp(&dot(normals[*b], direction)))
        .unwrap_or(0)
}

/// `vector` turned by unit quaternion `rotation` (`[x, y, z, w]`).
pub fn rotate(rotation: [f32; 4], vector: [f32; 3]) -> [f32; 3] {
    let axis = [rotation[0], rotation[1], rotation[2]];
    let twice = scale(cross(axis, vector), 2.0);
    add(add(vector, scale(twice, rotation[3])), cross(axis, twice))
}

pub(crate) fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(crate) fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub(crate) fn subtract(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(crate) fn scale(a: [f32; 3], by: f32) -> [f32; 3] {
    [a[0] * by, a[1] * by, a[2] * by]
}

pub(crate) fn length(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}

pub(crate) fn normalized(a: [f32; 3]) -> [f32; 3] {
    scale(a, 1.0 / length(a).max(f32::MIN_POSITIVE))
}
