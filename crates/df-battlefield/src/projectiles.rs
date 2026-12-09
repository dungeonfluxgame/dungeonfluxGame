//! Physical missiles: the models of arrows, crossbow bolts, javelins, thrown axes and daggers and
//! sling stones, and their flight. A missile flies an arc from its shooter's hand to where the
//! server's attack roll sends it: into the target on a hit, past it to the floor on a miss. A
//! thrown blade turns end over end. Models are built from a few lit boxes in the figures' vertex
//! layout, so the page draws them with the figures' motion; kept free of the GPU, so the shapes
//! and flights are tested natively.
use crate::figures::Vertex;
use crate::vfx::Model;

/// The light's direction (toward it), as the figures are lit.
const LIGHT: [f32; 3] = [0.38, 0.84, 0.38];
const AMBIENT: f32 = 0.45;
const WOOD: [f32; 3] = [0.45, 0.3, 0.17];
const STEEL: [f32; 3] = [0.86, 0.87, 0.9];
const FEATHER: [f32; 3] = [0.9, 0.86, 0.78];
const FEATHER_DARK: [f32; 3] = [0.6, 0.15, 0.12];
const LEATHER: [f32; 3] = [0.3, 0.18, 0.1];
const STONE: [f32; 3] = [0.5, 0.48, 0.44];
/// Turns a second of a thrown blade.
const SPIN_TURNS_PER_S: f32 = 3.0;
/// How far past its target a miss flies, in metres, and how far aside.
const MISS_PAST_M: f32 = 2.4;
const MISS_ASIDE_M: f32 = 0.55;

/// A missile's path: an arc from `from` to `to` rising `arc_m` above the straight line at its
/// middle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flight {
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub arc_m: f32,
}

impl Flight {
    /// The point `share` of the way along (0 at `from`, 1 at `to`).
    pub fn at(&self, share: f32) -> [f32; 3] {
        let share = share.clamp(0.0, 1.0);
        let lift = 4.0 * self.arc_m * share * (1.0 - share);
        std::array::from_fn(|axis| {
            self.from[axis]
                + (self.to[axis] - self.from[axis]) * share
                + if axis == 1 { lift } else { 0.0 }
        })
    }

    /// The unit direction of travel `share` of the way along.
    pub fn direction(&self, share: f32) -> [f32; 3] {
        let share = share.clamp(0.0, 1.0);
        let rise = 4.0 * self.arc_m * (1.0 - 2.0 * share);
        let along = [
            self.to[0] - self.from[0],
            self.to[1] - self.from[1] + rise,
            self.to[2] - self.from[2],
        ];
        normalise(along).unwrap_or([0.0, 0.0, 1.0])
    }

    /// The straight distance from start to end, in metres.
    pub fn length_m(&self) -> f32 {
        distance(self.from, self.to)
    }
}

/// Where a missile that misses lands: past `aim` along the line from `from`, to one side
/// (`seed`'s sign picks which), down at `floor_y`.
pub fn miss_point(from: [f32; 3], aim: [f32; 3], floor_y: f32, seed: f32) -> [f32; 3] {
    let (x, z) = (aim[0] - from[0], aim[2] - from[2]);
    let length = x.hypot(z).max(1e-4);
    let (x, z) = (x / length, z / length);
    let side = if seed.fract() < 0.5 { -1.0 } else { 1.0 };
    [
        aim[0] + x * MISS_PAST_M - z * MISS_ASIDE_M * side,
        floor_y,
        aim[2] + z * MISS_PAST_M + x * MISS_ASIDE_M * side,
    ]
}

/// Whether `model` turns end over end in flight.
pub fn spins(model: Model) -> bool {
    matches!(model, Model::Handaxe | Model::Dagger)
}

/// `model`'s triangles at `at`, pointing along `direction`, turned `spin` radians end over end,
/// appended to `out`.
pub fn add_missile(
    out: &mut Vec<Vertex>,
    model: Model,
    at: [f32; 3],
    direction: [f32; 3],
    spin: f32,
) {
    let frame = Frame::new(at, direction, spin);
    // Boxes as (middle, half sizes) along (right, up, forward), the head forward.
    let boxes: &[([f32; 3], [f32; 3], [f32; 3])] = match model {
        // Slim, but a shaft a little stouter than life and a pale fletching, so it reads from
        // across the room.
        Model::Arrow => &[
            ([0.0, 0.0, -0.3], [0.008, 0.008, 0.36], WOOD),
            ([0.0, 0.0, 0.08], [0.02, 0.005, 0.04], STEEL),
            ([0.0, 0.0, -0.6], [0.032, 0.002, 0.06], FEATHER),
            ([0.0, 0.0, -0.6], [0.002, 0.032, 0.06], FEATHER_DARK),
        ],
        Model::Quarrel => &[
            ([0.0, 0.0, -0.15], [0.011, 0.011, 0.19], WOOD),
            ([0.0, 0.0, 0.06], [0.018, 0.006, 0.03], STEEL),
            ([0.0, 0.0, -0.3], [0.022, 0.002, 0.035], LEATHER),
        ],
        Model::Javelin => &[
            ([0.0, 0.0, -0.45], [0.012, 0.012, 0.6], WOOD),
            ([0.0, 0.0, 0.2], [0.018, 0.006, 0.07], STEEL),
        ],
        Model::Handaxe => &[
            ([0.0, 0.0, 0.0], [0.014, 0.014, 0.18], WOOD),
            ([0.0, 0.06, 0.15], [0.006, 0.07, 0.04], STEEL),
        ],
        Model::Dagger => &[
            ([0.0, 0.0, 0.08], [0.018, 0.004, 0.11], STEEL),
            ([0.0, 0.0, -0.035], [0.045, 0.008, 0.008], STEEL),
            ([0.0, 0.0, -0.08], [0.01, 0.01, 0.045], LEATHER),
        ],
        Model::Stone => &[([0.0, 0.0, 0.0], [0.035, 0.03, 0.035], STONE)],
    };
    for &(middle, half, colour) in boxes {
        add_box(out, &frame, middle, half, colour);
    }
}

/// How far a blade has turned `elapsed_ms` into its flight, in radians.
pub fn spin_at(model: Model, elapsed_ms: f64) -> f32 {
    if spins(model) {
        (elapsed_ms / 1000.0) as f32 * SPIN_TURNS_PER_S * std::f32::consts::TAU
    } else {
        0.0
    }
}

/// A missile's local axes in the world: right, up and forward, its spin turning up and forward
/// about right.
struct Frame {
    at: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    forward: [f32; 3],
}

impl Frame {
    fn new(at: [f32; 3], direction: [f32; 3], spin: f32) -> Self {
        let forward = normalise(direction).unwrap_or([0.0, 0.0, 1.0]);
        let right = normalise(cross(forward, [0.0, 1.0, 0.0])).unwrap_or([1.0, 0.0, 0.0]);
        let up = cross(right, forward);
        let (sin, cos) = spin.sin_cos();
        Self {
            at,
            right,
            up: std::array::from_fn(|axis| up[axis] * cos - forward[axis] * sin),
            forward: std::array::from_fn(|axis| forward[axis] * cos + up[axis] * sin),
        }
    }

    fn point(&self, local: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|axis| {
            self.at[axis]
                + self.right[axis] * local[0]
                + self.up[axis] * local[1]
                + self.forward[axis] * local[2]
        })
    }

    fn direction(&self, local: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|axis| {
            self.right[axis] * local[0] + self.up[axis] * local[1] + self.forward[axis] * local[2]
        })
    }
}

/// A lit box about local `middle` with `half` sizes.
fn add_box(
    out: &mut Vec<Vertex>,
    frame: &Frame,
    middle: [f32; 3],
    half: [f32; 3],
    colour: [f32; 3],
) {
    // Each face: its normal axis and sign, then the two axes across it.
    for (axis, sign) in [
        (0, 1.0),
        (0, -1.0),
        (1, 1.0),
        (1, -1.0),
        (2, 1.0),
        (2, -1.0),
    ] {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let mut normal = [0.0; 3];
        normal[axis] = sign;
        let lit = shade(colour, frame.direction(normal));
        let corner = |a: f32, b: f32| {
            let mut local = middle;
            local[axis] += half[axis] * sign;
            local[u] += half[u] * a;
            local[v] += half[v] * b * sign;
            let [x, y, z] = frame.point(local);
            [x, y, z, lit[0], lit[1], lit[2], 1.0]
        };
        let (p, q, r, s) = (
            corner(-1.0, -1.0),
            corner(1.0, -1.0),
            corner(1.0, 1.0),
            corner(-1.0, 1.0),
        );
        out.extend([p, q, r, p, r, s]);
    }
}

fn shade(colour: [f32; 3], normal: [f32; 3]) -> [f32; 3] {
    let facing = normal[0] * LIGHT[0] + normal[1] * LIGHT[1] + normal[2] * LIGHT[2];
    let light = AMBIENT + (1.0 - AMBIENT) * facing.max(0.0);
    colour.map(|channel| channel * light)
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalise(vector: [f32; 3]) -> Option<[f32; 3]> {
    let length = vector.iter().map(|value| value * value).sum::<f32>().sqrt();
    (length > 1e-6).then(|| vector.map(|value| value / length))
}

/// The distance between two points, in metres.
pub fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3)
        .map(|axis| (b[axis] - a[axis]).powi(2))
        .sum::<f32>()
        .sqrt()
}
