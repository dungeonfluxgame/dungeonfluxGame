//! Anti-aliasing for the rigged figures (planning/battle-models.md, "Anti-aliasing"). In
//! [`AaMode::Multisample`] the figures are shaded once a pixel into their own four-sample layer,
//! hidden pixel by pixel by the scene's depth and sorted among themselves sample by sample; the
//! layer is resolved and laid over the scene inside the figures' screen rectangle
//! ([`screen_rect`]), and a one-sample pass writes their depth and velocity. Their highlight is
//! widened where the surface turns faster than a pixel can show ([`widened_alpha2`], specular
//! anti-aliasing). The page's half (`model_stage`, `model.wgsl`, `aa.wgsl`) is WebAssembly only;
//! the arithmetic here is tested natively.
use serde::{Deserialize, Serialize};

use crate::wire::{VfxLogEntry, VfxPhase};

/// The effect log recipe of the figures' anti-aliasing mode, logged once and on each change (part
/// [`AaMode::key`]).
pub const AA_RECIPE: &str = "feel:aa";

/// Samples a pixel in the figures' layer: the one multisample count WebGPU guarantees.
pub const MSAA_SAMPLES: u32 = 4;

/// How the rigged figures are anti-aliased. The tool panel's "Figures" section switches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AaMode {
    /// One sample a pixel and the plain highlight: the figures as first built.
    Off,
    /// Four samples a pixel at the figures' edges and the highlight widened by the surface's turn
    /// across a pixel.
    #[default]
    Multisample,
}

impl AaMode {
    pub const ALL: [Self; 2] = [Self::Off, Self::Multisample];

    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Multisample => "multisample",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.key() == key)
    }

    /// Whether the highlight is widened by [`widened_alpha2`].
    pub fn widens_highlights(self) -> bool {
        self == Self::Multisample
    }

    /// Its [`AA_RECIPE`] line at `at_ms`.
    pub fn log_entry(self, at_ms: f64) -> VfxLogEntry {
        VfxLogEntry {
            seq: 0,
            recipe: AA_RECIPE.to_owned(),
            part: self.key().to_owned(),
            phase: VfxPhase::Start,
            at_ms,
            duration_ms: 0.0,
            hit: None,
            play_ms: None,
        }
    }
}

/// What a target of the figures' layer holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerKind {
    /// Linear light with alpha, as the scene picture (`post::SCENE_FORMAT`).
    Colour,
    /// Depth, as the scene's (`countersplat_render::DEPTH_FORMAT`).
    Depth,
}

/// One target of the figures' layer, as big as the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerTarget {
    pub label: &'static str,
    pub kind: LayerKind,
    pub samples: u32,
    /// Whether a later pass reads it (else it is only drawn into).
    pub sampled: bool,
}

/// The figures' shaded colour, four samples a pixel, cleared to [`LAYER_CLEAR`] each frame.
pub const LAYER_COLOUR: LayerTarget = LayerTarget {
    label: "battlefield models layer",
    kind: LayerKind::Colour,
    samples: MSAA_SAMPLES,
    sampled: false,
};

/// The figures' own depth, four samples a pixel, which sorts them among themselves.
pub const LAYER_DEPTH: LayerTarget = LayerTarget {
    label: "battlefield models layer depth",
    kind: LayerKind::Depth,
    samples: MSAA_SAMPLES,
    sampled: false,
};

/// [`LAYER_COLOUR`] resolved to one sample a pixel ([`resolve`]), read by the composite.
pub const LAYER_RESOLVED: LayerTarget = LayerTarget {
    label: "battlefield models layer resolved",
    kind: LayerKind::Colour,
    samples: 1,
    sampled: true,
};

/// What the figures' layer starts each frame as: transparent black, so a pixel's alpha after the
/// resolve is the share of its samples a figure covers.
pub const LAYER_CLEAR: [f32; 4] = [0.0; 4];

/// The layer pixel the GPU's resolve makes of its `samples`: their mean. A figure writes alpha 1
/// over [`LAYER_CLEAR`], so the colour comes out premultiplied by the figure's coverage.
pub fn resolve(samples: &[[f32; 4]]) -> [f32; 4] {
    let count = samples.len().max(1) as f32;
    std::array::from_fn(|channel| samples.iter().map(|sample| sample[channel]).sum::<f32>() / count)
}

/// The scene pixel `scene` after the resolved `layer` pixel is laid over it, as the composite's
/// blend does (source one, destination one minus the source's alpha).
pub fn over(layer: [f32; 4], scene: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|channel| layer[channel] + scene[channel] * (1.0 - layer[3]))
}

/// How far past each figure's bounding sphere the composite reaches, in pixels: room for the
/// resolve's half-covered edge pixels.
pub const RECT_MARGIN_PX: f32 = 2.0;

/// The rectangle of a `size` screen (x, y, width, height in pixels, y down) that holds every one
/// of `spheres` (a world centre and radius in metres) seen through the column-major
/// `view_projection`. A sphere crossing the eye may cover the entire screen.
/// Reject whole spheres outside the viewing pyramid before projecting corners.
pub fn screen_rect(
    view_projection: &[f32; 16],
    spheres: impl IntoIterator<Item = ([f32; 3], f32)>,
    size: [u32; 2],
) -> Option<[u32; 4]> {
    let screen = [size[0] as f32, size[1] as f32];
    let mut low = [f32::INFINITY; 2];
    let mut high = [f32::NEG_INFINITY; 2];
    if size.contains(&0) {
        return None;
    }
    // An off-axis fighter behind a travelling lens used to request a
    // full-screen pass and cloth simulation when any box corner had w <= 0.
    // Test in world space so this also handles a sphere straddling w = 0.
    let m = view_projection;
    let planes = [0, 1].map(|axis| {
        let pad = 1. + 2. * RECT_MARGIN_PX / screen[axis];
        [-1., 1.].map(|side| {
            let p: [f32; 4] = std::array::from_fn(|i| pad * m[4 * i + 3] + side * m[4 * i + axis]);
            let length = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
            (p, length)
        })
    });
    for (centre, radius) in spheres {
        if planes.iter().flatten().any(|(p, length)| {
            let distance = p[0] * centre[0] + p[1] * centre[1] + p[2] * centre[2] + p[3];
            distance < -radius * length - 1e-4
        }) {
            continue;
        }
        for corner in 0..8 {
            let point: [f32; 3] = std::array::from_fn(|axis| {
                let side = if corner & (1 << axis) == 0 { -1.0 } else { 1.0 };
                centre[axis] + side * radius
            });
            let clip: [f32; 4] = std::array::from_fn(|row| {
                (0..3)
                    .map(|column| view_projection[column * 4 + row] * point[column])
                    .sum::<f32>()
                    + view_projection[12 + row]
            });
            if clip[3] <= 1e-4 {
                return (size[0] > 0 && size[1] > 0).then_some([0, 0, size[0], size[1]]);
            }
            let pixel = [
                (clip[0] / clip[3] * 0.5 + 0.5) * screen[0],
                (0.5 - clip[1] / clip[3] * 0.5) * screen[1],
            ];
            for axis in 0..2 {
                low[axis] = low[axis].min(pixel[axis]);
                high[axis] = high[axis].max(pixel[axis]);
            }
        }
    }
    let from: [f32; 2] = std::array::from_fn(|axis| (low[axis] - RECT_MARGIN_PX).floor().max(0.0));
    let to: [f32; 2] =
        std::array::from_fn(|axis| (high[axis] + RECT_MARGIN_PX).ceil().min(screen[axis]));
    if !(from[0] < to[0] && from[1] < to[1]) {
        return None;
    }
    Some([
        from[0] as u32,
        from[1] as u32,
        (to[0] - from[0]) as u32,
        (to[1] - from[1]) as u32,
    ])
}

/// The share of a pixel's footprint a surface normal's change across one pixel spreads over
/// (Tokuyoshi and Kaplanyan's screen-space variance, for a pixel filter half a pixel wide).
pub const NORMAL_SPREAD: f32 = 0.25;
/// The most the highlight is widened, in alpha squared: a glossy figure never turns matte.
pub const MOST_WIDENING: f32 = 0.18;

/// The highlight's `alpha2` (roughness to the fourth, `model.wgsl`) widened by `normal_change`,
/// the sum of the squared changes across one pixel, to the right and down, of the figure's
/// surface normal and of its normal map's: a highlight narrower than the pixels that show it
/// sparkles as the figure moves, so it is spread over the normals one pixel holds.
pub fn widened_alpha2(alpha2: f32, normal_change: f32) -> f32 {
    let widening = (2.0 * NORMAL_SPREAD * normal_change.max(0.0)).min(MOST_WIDENING);
    (alpha2 + widening).min(1.0)
}

/// The Blinn-Phong power of a highlight of `alpha2`.
pub fn highlight_power(alpha2: f32) -> f32 {
    2.0 / alpha2.max(1e-6) + 2.0
}

/// How bright a highlight widened from `alpha2` to `widened` is at its peak, so it reflects the
/// same light in all (the normalised Blinn-Phong peak, the power plus two).
pub fn highlight_scale(alpha2: f32, widened: f32) -> f32 {
    (highlight_power(widened) + 2.0) / (highlight_power(alpha2) + 2.0)
}
