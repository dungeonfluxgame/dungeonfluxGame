//! The colour grade's named presets and the white balance it applies, kept free of the page so
//! they are tested natively. The grade itself runs in the post pass (`post`).
use crate::wire::{GradeSettings, Tonemap};

/// The named presets, by key, with the label the panel shows.
pub const PRESETS: [(&str, &str); 5] = [
    ("battlefield", "Battlefield (default)"),
    ("neutral", "Neutral"),
    ("warm_dusk", "Warm dusk"),
    ("cold_dungeon", "Cold dungeon"),
    ("tabletop", "High-contrast tabletop"),
];

/// The preset named `key`.
pub fn preset(key: &str) -> Option<GradeSettings> {
    Some(match key {
        "battlefield" => GradeSettings::default(),
        "neutral" => GradeSettings::NEUTRAL,
        "warm_dusk" => GradeSettings {
            exposure_ev: 0.1,
            temperature: 28.0,
            tint: 4.0,
            contrast: 1.05,
            saturation: 1.05,
            vibrance: 0.15,
            lift: [0.004, 0.0015, 0.0],
            gamma: [1.0, 0.98, 0.94],
            gain: [1.05, 0.99, 0.9],
            tonemap: Tonemap::Filmic,
            vignette: 0.35,
            split_shadows: [0.95, 0.97, 1.08],
            split_highlights: [1.08, 1.0, 0.9],
            split_balance: 0.1,
        },
        "cold_dungeon" => GradeSettings {
            exposure_ev: -0.15,
            temperature: -35.0,
            tint: -4.0,
            contrast: 1.15,
            saturation: 0.75,
            vibrance: 0.1,
            lift: [0.0, 0.002, 0.006],
            gamma: [1.04, 1.0, 0.96],
            gain: [0.94, 1.0, 1.06],
            tonemap: Tonemap::Aces,
            vignette: 0.45,
            split_shadows: [0.9, 1.0, 1.12],
            split_highlights: [1.0, 1.0, 1.02],
            split_balance: -0.1,
        },
        "tabletop" => GradeSettings {
            exposure_ev: 0.3,
            temperature: -5.0,
            tint: 0.0,
            contrast: 1.3,
            saturation: 1.15,
            vibrance: 0.35,
            lift: [0.0; 3],
            gamma: [1.0; 3],
            gain: [1.02; 3],
            tonemap: Tonemap::Aces,
            vignette: 0.1,
            split_shadows: [1.0; 3],
            split_highlights: [1.0; 3],
            split_balance: 0.0,
        },
        _ => return None,
    })
}

/// The per-channel gains, in LMS cone space, that move white by `temperature` and `tint` (each
/// -100 to 100): the standard illuminant's chromaticity shifted along the daylight locus and
/// across it, as Unity's post-processing stack does.
pub fn white_balance(temperature: f32, tint: f32) -> [f32; 3] {
    let (t1, t2) = (temperature / 65.0, tint / 65.0);
    let x = 0.31271 - t1 * if t1 < 0.0 { 0.1 } else { 0.05 };
    let y = 2.87 * x - 3.0 * x * x - 0.275_095_07 + t2 * 0.05;
    let (big_x, big_y, big_z) = (x / y, 1.0, (1.0 - x - y) / y);
    let target = [
        0.7328 * big_x + 0.4296 * big_y - 0.1624 * big_z,
        -0.7036 * big_x + 1.6975 * big_y + 0.0061 * big_z,
        0.0030 * big_x + 0.0136 * big_y + 0.9834 * big_z,
    ];
    // D65 white in the same space.
    let white = [0.949_237, 1.035_42, 1.087_28];
    std::array::from_fn(|channel| white[channel] / target[channel])
}
