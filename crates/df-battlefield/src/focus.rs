//! The tilt-shift's focus, kept free of the page so it is tested natively. Focused on the figures
//! (the default), the sharp band spans the screen rows of every figure in view, eased as the
//! camera moves, so only the floor and the room nearer and farther than the fight soften: with the
//! camera looking down, rows are depths. Each figure's own box is also kept out of the blur, so no
//! figure, its base or what plays on it ever softens, even while the band eases. The shot sets
//! the strength: a wide view keeps the full miniature look at the frame's edges, the close follow
//! a lighter one, and a view from straight above none. `post.wgsl`'s `blur_amount` is the same
//! sum as [`blur_weight`], and its `clear_of_figures` as [`clear_of_figures`].

/// Camera-space depth of the ground where a splat has no opaque depth.
/// Fit a local plane across neighbouring grid centres so crossing a tile
/// boundary does not pull focus. Ignore missing squares and steep drops.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn floor_depth(
    grid: Option<&crate::wire::GridView>,
    target: [f32; 3],
    eye: [f32; 3],
    view: &[f32; 16],
    projection: &[f32; 16],
) -> [f32; 4] {
    let [x, _, z] = target;
    let sample = |x: f32, z: f32| {
        let g = grid?;
        let u = (x - g.origin_m[0]) / g.square_m - 0.5;
        let v = (z - g.origin_m[2]) / g.square_m - 0.5;
        let (mut sum, mut total) = (0., 0.);
        for i in [u.floor(), u.floor() + 1.] {
            for j in [v.floor(), v.floor() + 1.] {
                if i >= 0.
                    && j >= 0.
                    && let Some(y) = g.height_m(i as u16, j as u16)
                {
                    let w = (1. - (i - u).abs()) * (1. - (j - v).abs());
                    sum += w * y;
                    total += w;
                }
            }
        }
        (total > 0.001).then(|| sum / total)
    };
    let floor = sample(x, z).unwrap_or_else(|| grid.map_or(target[1] - 0.9, |g| g.origin_m[1]));
    let step = grid.map_or(1., |g| g.square_m.max(0.01)) * 0.5;
    let slope = |a: Option<f32>, b: Option<f32>| {
        let s = (b.unwrap_or(floor) - a.unwrap_or(floor)) / (step * 2.);
        s * (2. - s.abs() / 0.3).clamp(0., 1.)
    };
    let dx = slope(sample(x - step, z), sample(x + step, z));
    let dz = slope(sample(x, z - step), sample(x, z + step));
    // Limit extrapolation past the sampled patch, especially at low angles.
    let rise = dx * (eye[0] - x) + dz * (eye[2] - z);
    let altitude = (eye[1] - floor).max(0.10);
    let scale = (0.55 * altitude / rise.abs().max(0.0001)).min(1.);
    let above = altitude - rise * scale;
    let dot = |i: usize| (view[4 + i] - scale * (dx * view[i] + dz * view[8 + i])) / above;
    // Coefficients of reciprocal optical depth, including camera roll.
    [dot(2), -dot(0) / projection[0], dot(1) / projection[5], 0.]
}

/// The most figures kept sharp (the post pass's uniform holds this many boxes).
pub const MAX_FIGURES: usize = 16;
/// Room kept round a figure's box, as a share of the screen height.
const BOX_PAD: f32 = 0.012;
/// Room kept over and under the figures' rows in the band, as a share of the screen height.
const BAND_MARGIN: f32 = 0.05;
/// How far past a figure's box its sharpness fades into the blur, as a share of the screen height.
pub const FIGURE_FEATHER: f32 = 0.03;
/// The blur's strength for the close follow, and from this pitch (radians) down the blur is off:
/// a view from straight above has no depth to soften.
const CLOSE_STRENGTH: f32 = 0.45;
const TOP_DOWN_PITCH: f32 = 1.2;

/// A figure's box on the screen, in shares of its width and height from the top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FigureBox {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl FigureBox {
    /// The box round `points` (where a figure's bounds show, in shares of the screen from the top
    /// left) on a screen `aspect` wide, with a little room; `None` without points or when it is
    /// off the screen.
    pub fn around(points: &[[f32; 2]], aspect: f32) -> Option<Self> {
        let first = points.first()?;
        let (low, high) = points.iter().fold((*first, *first), |(low, high), point| {
            (
                [low[0].min(point[0]), low[1].min(point[1])],
                [high[0].max(point[0]), high[1].max(point[1])],
            )
        });
        let pad = [BOX_PAD / aspect.max(1e-3), BOX_PAD];
        let found = Self {
            min: [low[0] - pad[0], low[1] - pad[1]],
            max: [high[0] + pad[0], high[1] + pad[1]],
        };
        let shown =
            found.max[0] > 0.0 && found.min[0] < 1.0 && found.max[1] > 0.0 && found.min[1] < 1.0;
        shown.then_some(found)
    }
}

/// The sharp band: its centre and half height, in shares of the screen height from the top.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Band {
    pub centre: f32,
    pub half: f32,
}

impl Band {
    /// The band's top (the far edge of the focus) and bottom (its near edge).
    pub fn far_near(&self) -> (f32, f32) {
        (self.centre - self.half, self.centre + self.half)
    }
}

/// The band over the rows of `boxes`, a margin over and under, and at least `least_half` high.
pub fn band_of(boxes: &[FigureBox], least_half: f32) -> Option<Band> {
    let top = boxes.iter().map(|found| found.min[1]).reduce(f32::min)?;
    let bottom = boxes.iter().map(|found| found.max[1]).reduce(f32::max)?;
    let (top, bottom) = (top.max(0.0) - BAND_MARGIN, bottom.min(1.0) + BAND_MARGIN);
    Some(Band {
        centre: (top + bottom) * 0.5,
        half: ((bottom - top) * 0.5).max(least_half),
    })
}

/// The share of the settings' blur for a shot looking down at `pitch` (radians): all of it for a
/// `wide` view (Home, the whole battle), less for the close follow, none from straight above.
pub fn strength(pitch: f32, wide: bool) -> f32 {
    if pitch >= TOP_DOWN_PITCH {
        0.0
    } else if wide {
        1.0
    } else {
        CLOSE_STRENGTH
    }
}

/// How blurred the screen is at `uv` (shares from the top left), 0 sharp to 1: by its distance
/// from `band` (tilted `angle` radians) over `feather`, on a screen `aspect` wide, and 0 inside
/// any of `boxes`, rising to the band's over [`FIGURE_FEATHER`] past it.
pub fn blur_weight(
    uv: [f32; 2],
    band: Band,
    (feather, angle): (f32, f32),
    aspect: f32,
    boxes: &[FigureBox],
) -> f32 {
    let offset = [(uv[0] - 0.5) * aspect, uv[1] - band.centre];
    let across = [-angle.sin(), angle.cos()];
    let distance = (offset[0] * across[0] + offset[1] * across[1]).abs();
    let amount = smoothstep(band.half, band.half + feather.max(1e-4), distance);
    amount.min(clear_of_figures(uv, aspect, boxes))
}

/// How clear of the figures `uv` is on a screen `aspect` wide: 0 inside any of `boxes`, rising
/// to 1 over [`FIGURE_FEATHER`] past it. The tilt-shift's blur and the patina's motes, shafts
/// and grain (`post.wgsl`'s `clear_of_figures`) keep to it, so no figure softens or speckles.
pub fn clear_of_figures(uv: [f32; 2], aspect: f32, boxes: &[FigureBox]) -> f32 {
    boxes
        .iter()
        .take(MAX_FIGURES)
        .map(|found| {
            let outside = [
                (found.min[0] - uv[0]).max(uv[0] - found.max[0]).max(0.0) * aspect,
                (found.min[1] - uv[1]).max(uv[1] - found.max[1]).max(0.0),
            ];
            smoothstep(0.0, FIGURE_FEATHER, outside[0].hypot(outside[1]))
        })
        .fold(1.0, f32::min)
}

/// WGSL's `smoothstep`.
pub(crate) fn smoothstep(low: f32, high: f32, value: f32) -> f32 {
    let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
