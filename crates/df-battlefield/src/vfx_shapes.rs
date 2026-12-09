//! The pieces effects are drawn from, as vertices for the page's effect shader (`vfx.wgsl`):
//! billboards turned to the camera, beams turned about their axis, upright billboards, flat
//! decals on the floor, fans, columns and boxes. Each vertex carries its piece's mask (the
//! shape its fragment shader cuts), family, life and seed; the shader's family pattern colours
//! it. Kept free of the GPU, so the shapes are tested natively.

/// One effect vertex: position (3), corner offset in metres along the billboard's right and up
/// (2), axis (3) and expansion mode (1), texture u and v (2), family index, mask, life (0 to 1)
/// and seed (4), strength (1).
pub type VfxVertex = [f32; 16];

/// How the vertex shader places a vertex.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expand {
    /// At its position, as given.
    Fixed = 0,
    /// Its corner offset along the camera's right and up.
    Facing = 1,
    /// Its corner offset across its axis, turned to the camera (a beam).
    AboutAxis = 2,
    /// Its corner offset along the camera's level right and the world's up.
    Upright = 3,
}

/// The shape a piece's fragments are cut to; the numbers are `vfx.wgsl`'s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mask {
    /// A soft round glow.
    Disc = 0,
    /// A ring spreading out with its life.
    Ring = 1,
    /// A streak along u, soft across v.
    Beam = 2,
    /// A tapering trail, its head at u = 1.
    Trail = 3,
    /// A filled square with soft edges.
    Fill = 4,
    /// A fan: u out from its point, v across its angle.
    Fan = 5,
    /// A column's side: u round it, v up it.
    Column = 6,
    /// A blow's swept arc: u along it, v across it.
    Arc = 7,
    /// A shaft of light falling from above: v up it.
    Pillar = 8,
    /// A small turning sigil.
    Mark = 9,
    /// Motes rising: v up it.
    Motes = 10,
    /// A wall's face: u along it, v up it.
    Wall = 11,
    // The status looks and the figures' dressing below draw their own shape and motion; their
    // family only colours them.
    /// Drops running down and falling (sweat): v up it.
    Drips = 12,
    /// A ring on the floor that beats outward.
    Pulse = 13,
    /// Curling wisps rising (miasma, smoke, dread): v up it.
    Wisps = 14,
    /// Flames licking up from the feet, with embers: v up it.
    Flames = 15,
    /// Frost crystals round the edges: v up it.
    Frost = 16,
    /// Stars orbiting over the head.
    Stars = 17,
    /// Hearts rising over the head.
    Hearts = 18,
    /// A dizzy swirl over the head.
    Swirl = 19,
    /// A ring of chain links on the floor, turning slowly.
    Chains = 20,
    /// A ring of runes, spinning.
    Runes = 21,
    /// A dark band over the eyes.
    Veil = 22,
    /// Muffled rings, struck through.
    Hush = 23,
    /// A heart's beat: two quick pulses, then rest.
    Heartbeat = 24,
    /// A ring of light over the head.
    Halo = 25,
    /// Speed lines sweeping by: v up it.
    Streaks = 26,
    /// A turning crosshair sigil.
    Sigil = 27,
    /// A soft round contact shadow: darkens only.
    Shadow = 28,
    /// A shimmering shell (a ward).
    Ward = 31,
    /// One floating dust mote.
    Dust = 32,
    /// A few slow dark drops running down from the chest (bloodied): v up it.
    Blood = 33,
    // The effect masks below are crisper than those above 12: their family's pattern shades
    // them without breaking their lines.
    /// A swing's trail: u along it to its head at u = 1, v across it.
    Swing = 40,
    /// Crossed cuts (a slashing hit).
    Cut = 41,
    /// A star of sharp spikes (a piercing hit).
    Puncture = 42,
    /// A shock ring crumpling outward, with cracks (a bludgeoning hit).
    Shock = 43,
    /// Two rows of fangs closing as its life runs.
    Jaws = 45,
    /// Jagged lightning along u, branching.
    Chain = 46,
    /// A breath billowing out: u out from its source, v across it.
    Breath = 47,
    /// A shaft of light striking down, rays falling along it: v up it.
    Smite = 48,
    /// Smoke billowing up and darkening: v up it.
    Smoke = 49,
    /// A spark's streak: u along it to its hot head at u = 1. A neutral family's (steel's)
    /// sparks burn warm.
    Spark = 50,
    /// A puff of dust thrown up where something struck, swelling and settling as its life runs:
    /// v up it.
    Puff = 51,
}

/// How a piece is painted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paint {
    /// The family's index in the page's family table.
    pub family: u32,
    pub mask: Mask,
    /// How far through its life the piece is, 0 to 1.
    pub life: f32,
    /// A number per effect that varies its noise.
    pub seed: f32,
    /// Its brightness and opacity, 0 to 1 (fades in and out).
    pub strength: f32,
}

fn vertex(
    position: [f32; 3],
    corner: [f32; 2],
    axis: [f32; 3],
    expand: Expand,
    uv: [f32; 2],
    paint: &Paint,
) -> VfxVertex {
    [
        position[0],
        position[1],
        position[2],
        corner[0],
        corner[1],
        axis[0],
        axis[1],
        axis[2],
        expand as u32 as f32,
        uv[0],
        uv[1],
        paint.family as f32,
        paint.mask as u32 as f32,
        paint.life,
        paint.seed,
        paint.strength.clamp(0.0, 1.0),
    ]
}

fn quad(out: &mut Vec<VfxVertex>, corners: [VfxVertex; 4]) {
    let [a, b, c, d] = corners;
    out.extend([a, b, c, a, c, d]);
}

/// A glow `half` metres each way round `centre`, turned to the camera.
pub fn billboard(out: &mut Vec<VfxVertex>, centre: [f32; 3], half: f32, paint: &Paint) {
    let corner = |x: f32, y: f32| {
        vertex(
            centre,
            [x * half, y * half],
            [0.0; 3],
            Expand::Facing,
            [(x + 1.0) * 0.5, (1.0 - y) * 0.5],
            paint,
        )
    };
    quad(
        out,
        [
            corner(-1.0, -1.0),
            corner(1.0, -1.0),
            corner(1.0, 1.0),
            corner(-1.0, 1.0),
        ],
    );
}

/// An upright picture `half_width` each side of `bottom` and `height` tall, turned to the camera
/// about the vertical.
pub fn upright(
    out: &mut Vec<VfxVertex>,
    bottom: [f32; 3],
    half_width: f32,
    height: f32,
    paint: &Paint,
) {
    let corner = |x: f32, y: f32| {
        vertex(
            bottom,
            [x * half_width, y * height],
            [0.0, 1.0, 0.0],
            Expand::Upright,
            [(x + 1.0) * 0.5, y],
            paint,
        )
    };
    quad(
        out,
        [
            corner(-1.0, 0.0),
            corner(1.0, 0.0),
            corner(1.0, 1.0),
            corner(-1.0, 1.0),
        ],
    );
}

/// A beam `half_width` metres each side of the line from `from` to `to`, turned to the camera
/// about it; u runs from `from` (0) to `to` (1).
pub fn beam(
    out: &mut Vec<VfxVertex>,
    from: [f32; 3],
    to: [f32; 3],
    half_width: f32,
    paint: &Paint,
) {
    let axis = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    if axis.iter().all(|value| value.abs() <= f32::EPSILON) {
        return;
    }
    let corner = |at: [f32; 3], u: f32, side: f32| {
        vertex(
            at,
            [side * half_width, 0.0],
            axis,
            Expand::AboutAxis,
            [u, (side + 1.0) * 0.5],
            paint,
        )
    };
    quad(
        out,
        [
            corner(from, 0.0, -1.0),
            corner(to, 1.0, -1.0),
            corner(to, 1.0, 1.0),
            corner(from, 0.0, 1.0),
        ],
    );
}

/// A ribbon through `points`, `half_width` metres each side, turned to the camera about the
/// path at each point (the mean of the stretches meeting there), so neighbouring stretches share
/// their edge and the ribbon bends without a crack; u runs along the whole ribbon from its first
/// point (0) to its last (1), so its mask can taper and fade along it (a swing's smear, its head
/// at u = 1).
pub fn ribbon(out: &mut Vec<VfxVertex>, points: &[[f32; 3]], half_width: f32, paint: &Paint) {
    let stretches = points.len().saturating_sub(1).max(1) as f32;
    let step = |from: [f32; 3], to: [f32; 3]| -> Option<[f32; 3]> {
        let axis = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
        let length = axis.iter().map(|value| value * value).sum::<f32>().sqrt();
        (length > f32::EPSILON).then(|| axis.map(|value| value / length))
    };
    // The path's direction at point `index`: the mean of its stretches in and out.
    let tangent = |index: usize| -> Option<[f32; 3]> {
        let before = index
            .checked_sub(1)
            .and_then(|previous| step(points[previous], points[index]));
        let after = points
            .get(index + 1)
            .and_then(|&next| step(points[index], next));
        match (before, after) {
            (Some(a), Some(b)) => {
                let mean = [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
                Some(step([0.0; 3], mean).unwrap_or(b))
            }
            (one, other) => one.or(other),
        }
    };
    for (index, pair) in points.windows(2).enumerate() {
        let (from, to) = (pair[0], pair[1]);
        let Some(own) = step(from, to) else {
            continue;
        };
        let corner = |at: [f32; 3], axis: [f32; 3], u: f32, side: f32| {
            vertex(
                at,
                [side * half_width, 0.0],
                axis,
                Expand::AboutAxis,
                [u, (side + 1.0) * 0.5],
                paint,
            )
        };
        let (near, far) = (index as f32 / stretches, (index + 1) as f32 / stretches);
        let (near_axis, far_axis) = (
            tangent(index).unwrap_or(own),
            tangent(index + 1).unwrap_or(own),
        );
        quad(
            out,
            [
                corner(from, near_axis, near, -1.0),
                corner(to, far_axis, far, -1.0),
                corner(to, far_axis, far, 1.0),
                corner(from, near_axis, near, 1.0),
            ],
        );
    }
}

/// A flat piece through `corners` (in order round it), u along the first side and v along the
/// last.
pub fn decal(out: &mut Vec<VfxVertex>, corners: [[f32; 3]; 4], paint: &Paint) {
    let uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let corners: [VfxVertex; 4] = std::array::from_fn(|index| {
        vertex(
            corners[index],
            [0.0; 2],
            [0.0; 3],
            Expand::Fixed,
            uv[index],
            paint,
        )
    });
    quad(out, corners);
}

/// A level fan from `origin` toward the level unit `toward`, `length` metres long and
/// `half_angle` radians each side, in `steps` wedges; u runs out from the point, v across.
pub fn fan(
    out: &mut Vec<VfxVertex>,
    origin: [f32; 3],
    toward: [f32; 2],
    length: f32,
    half_angle: f32,
    steps: u16,
    paint: &Paint,
) {
    let heading = toward[0].atan2(toward[1]);
    let point = |share: f32| {
        let angle = heading + (share * 2.0 - 1.0) * half_angle;
        [
            origin[0] + angle.sin() * length,
            origin[1],
            origin[2] + angle.cos() * length,
        ]
    };
    let steps = steps.max(1);
    for step in 0..steps {
        let (a, b) = (
            f32::from(step) / f32::from(steps),
            f32::from(step + 1) / f32::from(steps),
        );
        let at = |position: [f32; 3], uv: [f32; 2]| {
            vertex(position, [0.0; 2], [0.0; 3], Expand::Fixed, uv, paint)
        };
        out.extend([
            at(origin, [0.0, (a + b) * 0.5]),
            at(point(a), [1.0, a]),
            at(point(b), [1.0, b]),
        ]);
    }
}

/// The side of an upright cylinder of `radius` standing on `bottom`, `height` tall, in `steps`
/// panels; u runs round it, v up it.
pub fn column(
    out: &mut Vec<VfxVertex>,
    bottom: [f32; 3],
    radius: f32,
    height: f32,
    steps: u16,
    paint: &Paint,
) {
    let steps = steps.max(3);
    let at = |step: u16, rise: f32| {
        let share = f32::from(step) / f32::from(steps);
        let angle = share * std::f32::consts::TAU;
        vertex(
            [
                bottom[0] + angle.cos() * radius,
                bottom[1] + rise * height,
                bottom[2] + angle.sin() * radius,
            ],
            [0.0; 2],
            [0.0; 3],
            Expand::Fixed,
            [share, rise],
            paint,
        )
    };
    for step in 0..steps {
        quad(
            out,
            [
                at(step, 0.0),
                at(step + 1, 0.0),
                at(step + 1, 1.0),
                at(step, 1.0),
            ],
        );
    }
}

/// An upright wall face from `from` to `to` (floor points), `height` tall; u along it, v up it.
pub fn wall(out: &mut Vec<VfxVertex>, from: [f32; 3], to: [f32; 3], height: f32, paint: &Paint) {
    decal(
        out,
        [
            from,
            to,
            [to[0], to[1] + height, to[2]],
            [from[0], from[1] + height, from[2]],
        ],
        paint,
    );
}

/// The sides and top of a box from `low` to `high` (opposite corners).
pub fn cube(out: &mut Vec<VfxVertex>, low: [f32; 3], high: [f32; 3], paint: &Paint) {
    let [x0, y0, z0] = low;
    let [x1, y1, z1] = high;
    let height = y1 - y0;
    for (from, to) in [
        ([x0, y0, z0], [x1, y0, z0]),
        ([x1, y0, z0], [x1, y0, z1]),
        ([x1, y0, z1], [x0, y0, z1]),
        ([x0, y0, z1], [x0, y0, z0]),
    ] {
        wall(out, from, to, height, paint);
    }
    decal(
        out,
        [[x0, y1, z0], [x1, y1, z0], [x1, y1, z1], [x0, y1, z1]],
        paint,
    );
}

/// A level square decal `radius` each way round `centre`, for a ring or disc mask.
pub fn ring(out: &mut Vec<VfxVertex>, centre: [f32; 3], radius: f32, paint: &Paint) {
    let [x, y, z] = centre;
    decal(
        out,
        [
            [x - radius, y, z - radius],
            [x + radius, y, z - radius],
            [x + radius, y, z + radius],
            [x - radius, y, z + radius],
        ],
        paint,
    );
}
