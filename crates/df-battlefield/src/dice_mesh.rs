//! The dice tray's triangles: each die's faces and printed numbers (from `df_battle_dice::solids`
//! and the numbers a throw gave it), its shadow on the felt, and the felt and brass rim of the
//! tray. Built on every target so it is tested natively; `crate::dice_stage` draws it.
use df_battle_dice::solids::{Solid, label_text, needs_underline};
use df_battle_dice::wire::{DIE_RADIUS_MM, DieKind, TRAY_HALF_LENGTH_MM, TRAY_HALF_WIDTH_MM};

/// One vertex: position (3), normal (3), texture place (2), share toward the face's middle (1),
/// material (1), die (1).
pub type DiceVertex = [f32; 11];

/// What a triangle is made of; the shader picks its look by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Material {
    Die = 0,
    Numeral = 1,
    Felt = 2,
    Brass = 3,
    Shadow = 4,
}

/// The tray, its rim and its words stay inside this much of the page from its middle to each
/// edge (-1 to 1): the TV-safe 5% margin.
pub const TRAY_SAFE: f32 = 0.9;

/// How far to move a tray whose rim spans `low` to `high` on the page (-1 to 1 across and up)
/// so all of it is inside `TRAY_SAFE`, measured as it rests, `slide` (page units) under its
/// place as it arrives or leaves: it slides in from under the screen, never sideways out of it.
pub fn kept_on_screen(low: [f32; 2], high: [f32; 2], slide: f32) -> [f32; 2] {
    let along = |low: f32, high: f32| {
        if high - low >= 2.0 * TRAY_SAFE {
            -(low + high) * 0.5
        } else if low < -TRAY_SAFE {
            -TRAY_SAFE - low
        } else if high > TRAY_SAFE {
            TRAY_SAFE - high
        } else {
            0.0
        }
    };
    [
        along(low[0], high[0]),
        along(low[1] + slide, high[1] + slide),
    ]
}

/// The tray's parts carry this die index: they never move.
pub const TRAY_PIECE: f32 = 255.0;
/// The printed numbers' cells in the numeral atlas, in order; `_` marks an underlined number.
pub const GLYPHS: [&str; 31] = [
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17",
    "18", "19", "20", "0", "00", "30", "40", "50", "60", "70", "80", "90", "6_", "9_",
];
/// The atlas is this many cells across and down.
pub const ATLAS_COLUMNS: u32 = 8;
pub const ATLAS_ROWS: u32 = 4;
/// The rim's height above the felt and its thickness, in the tray's metres.
pub const RIM_HEIGHT_M: f32 = 0.42;
pub const RIM_THICKNESS_M: f32 = 0.22;
/// A printed number floats this far above its face, in the tray's metres, so it never flickers
/// into it.
const NUMERAL_LIFT_M: f32 = 0.004;
/// A number's square as a share of the distance from its face's middle to the nearest edge.
const NUMERAL_SHARE: f32 = 1.48;
const D4_NUMERAL_SHARE: f32 = 0.8;
/// A die's shadow reaches this far from its middle, as a share of its radius.
const SHADOW_SHARE: f32 = 1.35;

/// The atlas cell of the number `label` printed on a die of `kind`.
pub fn glyph_cell(kind: DieKind, label: u8) -> Option<usize> {
    let mut text = label_text(kind, label);
    if needs_underline(kind, label) || (kind == DieKind::D6 && label == 6) {
        text.push('_');
    }
    GLYPHS.iter().position(|glyph| *glyph == text)
}

/// The texture corners of atlas cell `cell`: left, top, right, bottom.
fn cell_rectangle(cell: usize) -> [f32; 4] {
    let column = (cell as u32 % ATLAS_COLUMNS) as f32;
    let row = (cell as u32 / ATLAS_COLUMNS) as f32;
    let (width, height) = (1.0 / ATLAS_COLUMNS as f32, 1.0 / ATLAS_ROWS as f32);
    [
        column * width,
        row * height,
        (column + 1.0) * width,
        (row + 1.0) * height,
    ]
}

/// Die `die`'s triangles, in its own frame (tray metres), with `labels` printed (a throw's
/// numbers, in `Solid` order), and its shadow.
pub fn die_triangles(kind: DieKind, labels: &[u8], die: usize) -> Vec<DiceVertex> {
    let solid = Solid::of(kind);
    let radius_m = DIE_RADIUS_MM / 1000.0;
    let die = die as f32;
    let mut vertices = Vec::new();
    let corner = |index: usize| solid.corners[index].map(|axis| axis * radius_m);
    for (face_index, face) in solid.faces.iter().enumerate() {
        let normal = solid.normals[face_index];
        let count = face.len() as f32;
        let middle = face.iter().fold([0.0; 3], |sum, index| {
            add(sum, scale(corner(*index), 1.0 / count))
        });
        for index in 0..face.len() {
            let (from, to) = (corner(face[index]), corner(face[(index + 1) % face.len()]));
            for (point, inner) in [(middle, 1.0), (from, 0.0), (to, 0.0)] {
                vertices.push(vertex(point, normal, [0.0, 0.0], inner, Material::Die, die));
            }
        }
        let inradius = face
            .iter()
            .enumerate()
            .map(|(index, start)| {
                let end = face[(index + 1) % face.len()];
                distance_to_line(middle, corner(*start), corner(end))
            })
            .fold(f32::INFINITY, f32::min);
        let lifted = add(middle, scale(normal, NUMERAL_LIFT_M));
        if kind == DieKind::D4 {
            for corner_index in face {
                let toward = subtract(corner(*corner_index), middle);
                let place = add(lifted, scale(toward, 0.5));
                let label = labels.get(*corner_index).copied().unwrap_or(0);
                let at = NumeralPlace {
                    place,
                    normal,
                    up: toward,
                    side: inradius * D4_NUMERAL_SHARE,
                };
                add_numeral(&mut vertices, kind, label, at, die);
            }
        } else {
            let toward = subtract(corner(face[0]), middle);
            let label = labels.get(face_index).copied().unwrap_or(0);
            let at = NumeralPlace {
                place: lifted,
                normal,
                up: toward,
                side: inradius * NUMERAL_SHARE,
            };
            add_numeral(&mut vertices, kind, label, at, die);
        }
    }
    let reach = radius_m * SHADOW_SHARE;
    add_quad(
        &mut vertices,
        [
            [-reach, 0.0, -reach],
            [reach, 0.0, -reach],
            [reach, 0.0, reach],
            [-reach, 0.0, reach],
        ],
        [0.0, 1.0, 0.0],
        [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
        Material::Shadow,
        die,
    );
    vertices
}

/// Where a printed number lies: a square of side `side` centred on `place`, upright toward `up`,
/// on a face with outward `normal`.
struct NumeralPlace {
    place: [f32; 3],
    normal: [f32; 3],
    up: [f32; 3],
    side: f32,
}

fn add_numeral(
    vertices: &mut Vec<DiceVertex>,
    kind: DieKind,
    label: u8,
    at: NumeralPlace,
    die: f32,
) {
    let Some(cell) = glyph_cell(kind, label) else {
        return;
    };
    let NumeralPlace {
        place,
        normal,
        up,
        side,
    } = at;
    let up = normalized(subtract(up, scale(normal, dot(up, normal))));
    let right = cross(up, normal);
    let half = side / 2.0;
    let at = |across: f32, along: f32| add(place, add(scale(right, across), scale(up, along)));
    let [left, top, right_edge, bottom] = cell_rectangle(cell);
    add_quad(
        vertices,
        [
            at(-half, -half),
            at(half, -half),
            at(half, half),
            at(-half, half),
        ],
        normal,
        [
            [left, bottom],
            [right_edge, bottom],
            [right_edge, top],
            [left, top],
        ],
        Material::Numeral,
        die,
    );
}

/// The felt and the brass rim around it.
pub fn tray_triangles() -> Vec<DiceVertex> {
    let (length, width) = (TRAY_HALF_LENGTH_MM / 1000.0, TRAY_HALF_WIDTH_MM / 1000.0);
    let mut vertices = Vec::new();
    add_quad(
        &mut vertices,
        [
            [-length, 0.0, width],
            [length, 0.0, width],
            [length, 0.0, -width],
            [-length, 0.0, -width],
        ],
        [0.0, 1.0, 0.0],
        // The felt's place runs -1 to 1 along its length and width (`dice.wgsl` reads it).
        [[-1.0, 1.0], [1.0, 1.0], [1.0, -1.0], [-1.0, -1.0]],
        Material::Felt,
        TRAY_PIECE,
    );
    let (thick, high) = (RIM_THICKNESS_M, RIM_HEIGHT_M);
    let outer = [length + thick, width + thick];
    // The long walls, then the short ones between them.
    let walls = [
        ([-outer[0], width], [outer[0], outer[1]]),
        ([-outer[0], -outer[1]], [outer[0], -width]),
        ([length, -width], [outer[0], width]),
        ([-outer[0], -width], [-length, width]),
    ];
    for (low, high_corner) in walls {
        add_box(
            &mut vertices,
            [low[0], 0.0, low[1]],
            [high_corner[0], high, high_corner[1]],
        );
    }
    vertices
}

/// An axis-aligned brass box from `low` to `high`, all faces but its bottom.
fn add_box(vertices: &mut Vec<DiceVertex>, low: [f32; 3], high: [f32; 3]) {
    let [x0, y0, z0] = low;
    let [x1, y1, z1] = high;
    let sides: [([[f32; 3]; 4], [f32; 3]); 5] = [
        (
            [[x0, y1, z1], [x1, y1, z1], [x1, y1, z0], [x0, y1, z0]],
            [0.0, 1.0, 0.0],
        ),
        (
            [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]],
            [0.0, 0.0, 1.0],
        ),
        (
            [[x1, y0, z0], [x0, y0, z0], [x0, y1, z0], [x1, y1, z0]],
            [0.0, 0.0, -1.0],
        ),
        (
            [[x1, y0, z1], [x1, y0, z0], [x1, y1, z0], [x1, y1, z1]],
            [1.0, 0.0, 0.0],
        ),
        (
            [[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]],
            [-1.0, 0.0, 0.0],
        ),
    ];
    for (corners, normal) in sides {
        let texture = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        add_quad(
            vertices,
            corners,
            normal,
            texture,
            Material::Brass,
            TRAY_PIECE,
        );
    }
}

/// Two triangles of the counter-clockwise quad `corners`.
fn add_quad(
    vertices: &mut Vec<DiceVertex>,
    corners: [[f32; 3]; 4],
    normal: [f32; 3],
    texture: [[f32; 2]; 4],
    material: Material,
    die: f32,
) {
    for index in [0, 1, 2, 0, 2, 3] {
        vertices.push(vertex(
            corners[index],
            normal,
            texture[index],
            0.0,
            material,
            die,
        ));
    }
}

fn vertex(
    point: [f32; 3],
    normal: [f32; 3],
    texture: [f32; 2],
    inner: f32,
    material: Material,
    die: f32,
) -> DiceVertex {
    [
        point[0],
        point[1],
        point[2],
        normal[0],
        normal[1],
        normal[2],
        texture[0],
        texture[1],
        inner,
        material as u8 as f32,
        die,
    ]
}

fn distance_to_line(point: [f32; 3], start: [f32; 3], end: [f32; 3]) -> f32 {
    let along = subtract(end, start);
    let offset = subtract(point, start);
    let share = (dot(offset, along) / dot(along, along).max(f32::MIN_POSITIVE)).clamp(0.0, 1.0);
    let nearest = add(start, scale(along, share));
    dot(subtract(point, nearest), subtract(point, nearest)).sqrt()
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn subtract(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: [f32; 3], by: f32) -> [f32; 3] {
    [a[0] * by, a[1] * by, a[2] * by]
}

fn normalized(a: [f32; 3]) -> [f32; 3] {
    scale(a, 1.0 / dot(a, a).sqrt().max(f32::MIN_POSITIVE))
}
