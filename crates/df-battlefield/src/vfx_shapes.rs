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
    /// Facing, with a world-space shutter-open displacement in the axis.
    Exposed = 4,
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
    Mandala = 52,
    Star = 53,
    Corona = 54,
    Combustion = 55,
    Facet = 56,
    Torrent = 57,
    Shockfront = 58,
    FireStream = 59,
    Discharge = 60,
    Cinder = 61,
    Soot = 62,
    Radiance = 63,
    Char = 64,
    Wisp = 65,
    GroundFlash = 66,
    FireCore = 67,
    /// Low-angle firelight across the ground, with a broken leading edge.
    FireSpill = 68,
    /// Turbulent sheet expanding with an area blast, below the lifted plumes.
    FireWave = 69,
    /// Incandescent contact with a posed weapon edge.
    Contact = 70,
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
    exposed_billboard(out, centre, centre, half, paint);
}

/// The same six vertices as a normal glow. The axis is unused by facing
/// billboards, so it can carry the displacement back to shutter open.
pub fn exposed_billboard(
    out: &mut Vec<VfxVertex>,
    centre: [f32; 3],
    opened: [f32; 3],
    half: f32,
    paint: &Paint,
) {
    let delta = std::array::from_fn(|i| opened[i] - centre[i]);
    let expand = if delta == [0.0; 3] {
        Expand::Facing
    } else {
        Expand::Exposed
    };
    let corner = |x: f32, y: f32| {
        vertex(
            centre,
            [x * half, y * half],
            delta,
            expand,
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

/// Carry the full height on both triangles so the GPU can bound a vertical
/// volume from above as well as from the side. The corner alone is zero at the ground.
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
            [0.0, height, 0.0],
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

/// A swept blade ribbon through `(blade_base, tip)` world-space pairs (`Expand::Fixed`):
/// `u` runs along the trail from its oldest tail (`0.0`) to its live head (`1.0`), and `v` runs
/// across the blade from its inner edge (`0.0`, just past the hilt) through its hot cutting line
/// (`0.5`, in the fast-moving outer third) to just past its tip (`1.0`), so `Mask::Swing`
/// (`swing_mask` in `vfx.wgsl`) forms a crescent blade trail automatically scaled to every blade.
pub fn blade_ribbon(out: &mut Vec<VfxVertex>, edges: &[([f32; 3], [f32; 3])], paint: &Paint) {
    if edges.len() < 2 {
        return;
    }
    let stretches = (edges.len() - 1) as f32;
    let span_point = |base: [f32; 3], tip: [f32; 3], share: f32| -> [f32; 3] {
        std::array::from_fn(|axis| base[axis] + (tip[axis] - base[axis]) * share)
    };
    let corner = |position: [f32; 3], u: f32, v: f32| {
        vertex(position, [0.0; 2], [0.0; 3], Expand::Fixed, [u, v], paint)
    };
    for (index, pair) in edges.windows(2).enumerate() {
        let ((base_a, tip_a), (base_b, tip_b)) = (pair[0], pair[1]);
        let (u0, u1) = (index as f32 / stretches, (index + 1) as f32 / stretches);
        let inner_a = span_point(base_a, tip_a, 0.22);
        let outer_a = span_point(base_a, tip_a, 1.12);
        let inner_b = span_point(base_b, tip_b, 0.22);
        let outer_b = span_point(base_b, tip_b, 1.12);
        quad(
            out,
            [
                corner(inner_a, u0, 0.0),
                corner(inner_b, u1, 0.0),
                corner(outer_b, u1, 1.0),
                corner(outer_a, u0, 1.0),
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

/// A sustained spell on one figure. Use the same pieces as Mark, Rise, Chain
/// and projectile impacts, including their depth tests and family shader.
#[derive(Clone, Copy)]
pub struct SpellAura {
    pub family: u32,
    pub shader: crate::vfx::Shader,
    pub base: [f32; 3],
    pub height: f32,
    pub intensity: f32,
}

impl SpellAura {
    pub fn emit(&self, out: &mut Vec<VfxVertex>, seconds: f32) {
        use crate::vfx::Shader;
        use std::f32::consts::{PI, TAU};

        if self.intensity <= 0.0 {
            return;
        }
        let [x, y, z] = self.base;
        let h = self.height;
        let ground = y + 0.035;
        let paint = |mask, seed, life, gain| Paint {
            family: self.family,
            mask,
            seed,
            life,
            strength: self.intensity * gain,
        };
        ring(
            out,
            [x, ground, z],
            h * 0.415,
            &paint(Mask::Mark, 0.31, 0.0, 0.60),
        );

        // Independent lifetimes and a continuous orbit. Each mote fades out
        // before it wraps from the shoulders back to the ground.
        let (rate, orbit, width, rise) = match self.shader {
            Shader::Fire => (0.77, 0.27, 0.142, 0.49),
            Shader::Frost => (0.29, 0.0, 0.105, 0.36),
            Shader::Lightning => (1.14, 0.74, 0.13, 0.47),
            Shader::Healing | Shader::Radiant => (0.36, 0.43, 0.110, 0.56),
            Shader::Necrotic | Shader::Poison => (0.34, -0.31, 0.159, 0.53),
            _ => (0.46, 0.56, 0.108, 0.45),
        };
        let strands = if self.shader == Shader::Lightning {
            4
        } else {
            7
        };
        for i in 0..strands {
            let seed = (0.19 + i as f32 * 0.618034).fract();
            let life = (seconds * rate * (0.85 + 0.3 * seed) + seed).fract();
            let angle = TAU * i as f32 / strands as f32 + seconds * orbit + seed * 0.39;
            let radius = h * (0.238 + 0.078 * seed);
            let at =
                |a: f32, up: f32| [x + radius * a.cos(), ground + h * up, z + radius * a.sin()];
            let foot = at(angle, 0.0);
            let tall = rise * (0.64 + 0.48 * seed);
            let fade = (PI * life).sin();
            if self.shader == Shader::Lightning {
                // The root and tip of every bolt stay on real world points.
                // The visible contact travels with the glowing tip.
                let tip = at(angle + 0.77, tall * (0.5 + 0.5 * life));
                beam(
                    out,
                    foot,
                    tip,
                    width * h,
                    &paint(Mask::Chain, seed, life, 0.64 * fade),
                );
                billboard(
                    out,
                    tip,
                    0.069 * h,
                    &paint(Mask::Disc, seed, life, 0.64 * fade),
                );
            } else {
                upright(
                    out,
                    foot,
                    width * h,
                    tall,
                    &paint(Mask::Motes, seed, life, 0.49),
                );
                let up = if self.shader == Shader::Frost {
                    1.0 - life
                } else {
                    life
                };
                let tip = at(angle + life * 0.85, 0.08 + up * (tall + 0.045).min(0.62));
                billboard(
                    out,
                    tip,
                    (0.032 + 0.025 * seed) * h,
                    &paint(Mask::Disc, seed, life, 0.61 * fade),
                );
            }
        }

        // Two fine helices lift the warmer lights through the rising particles.
        if matches!(
            self.shader,
            Shader::Arcane | Shader::Healing | Shader::Radiant
        ) {
            for side in [0.0, PI] {
                let points: [[f32; 3]; 12] = std::array::from_fn(|i| {
                    let t = i as f32 / 11.0;
                    let a = side + seconds * orbit * 1.5 - 3.4 * t;
                    let r = h * (0.32 - 0.085 * t);
                    [
                        x + r * a.cos(),
                        ground + h * (0.065 + 0.38 * t),
                        z + r * a.sin(),
                    ]
                });
                ribbon(
                    out,
                    &points,
                    h * 0.022,
                    &paint(Mask::Trail, side, 0.0, 0.42),
                );
            }
        }
    }
}

/// A single charge, arcing release and impact in the creator. The horizontal
/// axis is fixed at release, so orbiting does not drag the landing point.
#[derive(Clone, Copy)]
pub struct SpellCast {
    pub spell: SpellAura,
    pub toward_eye: [f32; 2],
    pub elapsed: f32,
}

impl SpellCast {
    pub const DURATION: f32 = 2.45;

    pub fn emit(&self, out: &mut Vec<VfxVertex>, seconds: f32) {
        self.emit_exposed(out, seconds, 0.0);
    }

    pub fn emit_exposed(&self, out: &mut Vec<VfxVertex>, seconds: f32, shutter_seconds: f32) {
        use crate::vfx::Shader;
        use std::f32::consts::TAU;

        let t = self.elapsed;
        let spell = self.spell;
        if !(0.0..Self::DURATION).contains(&t) || spell.intensity <= 0.0 {
            return;
        }
        let [x, y, z] = spell.base;
        let [fx, fz] = self.toward_eye;
        let h = spell.height;
        let point = |left: f32, up: f32, forward: f32| {
            [
                x + h * (fx * forward - fz * left),
                y + h * up,
                z + h * (fz * forward + fx * left),
            ]
        };
        let paint = |mask, seed, life, gain| Paint {
            family: spell.family,
            mask,
            seed,
            life,
            strength: spell.intensity * gain,
        };
        let travel = |u: f32| {
            point(
                0.18 + 0.34 * u,
                0.52 + u * (0.6 - 0.99 * u),
                0.19 - 0.11 * u,
            )
        };
        let launch = 0.46;
        let impact = 0.94;
        let flight = ((t - launch) / (impact - launch)).clamp(0.0, 1.0);
        let lightning = spell.shader == Shader::Lightning;
        if t < impact {
            let charge = (t / launch).min(1.0);
            let gain = (0.36 + 0.32 * charge) * (1.0 - flight);
            ring(
                out,
                point(0.0, 0.025, 0.0),
                h * (0.28 + charge * 0.17),
                &paint(Mask::Mark, 0.37, charge, gain),
            );
            for i in 0..5 {
                let a = i as f32 * TAU / 5.0 + 5.0 * t;
                let radius = 0.16 - 0.12 * charge;
                billboard(
                    out,
                    point(0.18 + radius * a.cos(), 0.52 + radius * a.sin(), 0.19),
                    0.043 * h,
                    &paint(Mask::Disc, i as f32 * 0.19, charge, gain),
                );
            }
            let open = (flight - shutter_seconds.clamp(0.0, 0.06) / (impact - launch)).max(0.0);
            exposed_billboard(
                out,
                travel(flight),
                travel(open),
                h * (0.105 + 0.088 * charge),
                &paint(Mask::Disc, 0.12, flight, 0.77),
            );
        }
        if t > launch && t < impact + 0.23 {
            let tail = ((t - impact) / 0.23).clamp(0.0, 1.0);
            let points: [[f32; 3]; 12] =
                std::array::from_fn(|i| travel(tail + (flight - tail) * i as f32 / 11.0));
            let (mask, width) = if lightning {
                (Mask::Chain, 0.115)
            } else {
                (Mask::Trail, 0.082)
            };
            ribbon(
                out,
                &points,
                h * width,
                &paint(mask, 0.84, flight, 0.77 * (1.0 - tail)),
            );
        }
        if t < impact {
            return;
        }
        let life = (t - impact) / (Self::DURATION - impact);
        let fade = (1.0 - life) * (1.0 - life);
        let hit = point(0.52, 0.0, 0.08);
        let ground = [hit[0], hit[1] + 0.037, hit[2]];
        let landing = SpellAura {
            base: hit,
            height: h * (0.73 + 0.28 * life),
            intensity: spell.intensity * (1.0 - life * life),
            ..spell
        };
        landing.emit(out, seconds);
        let spread = (life * 1.85).min(1.0);
        ring(
            out,
            ground,
            h * (0.14 + 0.57 * spread),
            &paint(Mask::Ring, 0.84, life, 0.66 * fade),
        );
        billboard(
            out,
            travel(1.0),
            h * (0.25 + 0.38 * life),
            &paint(Mask::Disc, 0.27, life, 0.89 * fade),
        );
        // Arc fragments rise, fan out and extinguish individually. The same
        // streaks, glints and branching strokes appear on combat impacts.
        for i in 0..12 {
            let seed = (i as f32 * 0.618034 + 0.21).fract();
            let a = TAU * (i as f32 / 12.0 + 0.05 * seed);
            let phase = (life - seed * 0.105) * (1.26 + seed * 0.52);
            if !(0.0..1.0).contains(&phase) {
                continue;
            }
            let fly = |u: f32| {
                let r = u * (0.26 + seed * 0.36);
                let up = 0.13 + u * (0.95 + 0.91 * seed - 0.99 * u);
                point(0.52 + r * a.cos(), up, 0.08 + r * a.sin())
            };
            let gain = 0.48 * (1.0 - phase * phase) * (phase * 7.0).min(1.0);
            let head = fly(phase);
            let tail = fly((phase - if lightning { 0.4 } else { 0.12 }).max(0.0));
            let (mask, width) = if lightning {
                (Mask::Chain, 0.057)
            } else {
                (Mask::Spark, 0.016)
            };
            beam(out, tail, head, h * width, &paint(mask, seed, phase, gain));
            billboard(out, head, 0.052 * h, &paint(Mask::Disc, seed, phase, gain));
        }
    }
}

#[cfg(test)]
mod aura_tests {
    use super::*;
    use crate::vfx::Shader;

    #[test]
    fn cast_motion_uses_the_curve_without_new_vertices() {
        assert_eq!(std::mem::size_of::<VfxVertex>(), 64);
        let cast = SpellCast {
            spell: SpellAura {
                family: 2,
                shader: Shader::Arcane,
                base: [0.0; 3],
                height: 1.8,
                intensity: 1.0,
            },
            toward_eye: [0.0, 1.0],
            elapsed: 0.73,
        };
        let mut lit = Vec::new();
        let mut sharp = Vec::new();
        cast.emit_exposed(&mut lit, 3.0, 0.025);
        cast.emit(&mut sharp, 3.0);
        assert_eq!(lit.len(), sharp.len());
        let mut old = Vec::new();
        SpellCast {
            elapsed: cast.elapsed - 0.025,
            ..cast
        }
        .emit(&mut old, 3.0);
        let mut count = 0;
        for (idx, v) in lit.iter().enumerate() {
            if v[8] == Expand::Exposed as u32 as f32 {
                count += 1;
                for k in 0..3 {
                    assert!((v[k] + v[k + 5] - old[idx][k]).abs() < 1e-5);
                }
            }
        }
        assert_eq!(count, 6);
    }

    #[test]
    fn cast_arrives_then_expires() {
        let mut cast = SpellCast {
            spell: SpellAura {
                family: 2,
                shader: Shader::Fire,
                base: [0.0; 3],
                height: 1.8,
                intensity: 1.0,
            },
            toward_eye: [0.0, 1.0],
            elapsed: 0.0,
        };
        let mut vertices = Vec::new();
        for (elapsed, expected) in [
            (0.1, Mask::Mark),
            (0.65, Mask::Trail),
            (1.1, Mask::Ring),
            (2.1, Mask::Motes),
        ] {
            vertices.clear();
            cast.elapsed = elapsed;
            cast.emit(&mut vertices, elapsed);
            assert!(vertices.iter().any(|v| v[12] == expected as u32 as f32));
            assert!(vertices.iter().flatten().all(|v| v.is_finite()));
        }
        vertices.clear();
        cast.elapsed = SpellCast::DURATION;
        cast.emit(&mut vertices, cast.elapsed);
        assert!(vertices.is_empty());
    }

    #[test]
    fn auras_use_gameplay_pieces_and_fade_to_zero() {
        for shader in [
            Shader::Fire,
            Shader::Frost,
            Shader::Lightning,
            Shader::Healing,
            Shader::Arcane,
            Shader::Necrotic,
        ] {
            let mut aura = SpellAura {
                family: 3,
                shader,
                base: [2.0, 1.0, -1.0],
                height: 1.8,
                intensity: 0.0,
            };
            let mut vertices = Vec::new();
            aura.emit(&mut vertices, 0.0);
            assert!(vertices.is_empty());
            aura.intensity = 1.0;
            aura.emit(&mut vertices, 0.0);
            assert_eq!(vertices[0][12], Mask::Mark as u32 as f32);
            let strand = if shader == Shader::Lightning {
                Mask::Chain
            } else {
                Mask::Motes
            };
            assert!(vertices.iter().any(|v| v[12] == strand as u32 as f32));
            let mut next = Vec::new();
            aura.emit(&mut next, 0.1);
            assert_ne!(vertices, next);
            for v in vertices.iter().chain(&next) {
                assert!(v.iter().all(|x| x.is_finite()));
                assert_eq!(v[11], 3.0);
                assert!((0.0..=1.0).contains(&v[15]));
                assert!(v[1] + v[4] < aura.base[1] + 0.81 * aura.height);
            }
        }
    }
}
