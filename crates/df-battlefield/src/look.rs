//! The look in the page address, so a look can be shared. The tilt-shift:
//! `?ts=1&tsc=0.55&tsh=0.2&tsf=0.15&tsb=12&tsa=0&tsx=0`. The colour grade: `gp=<preset>` starts
//! from a named preset (`grade::PRESETS`), then `gx` (exposure), `gt` (temperature), `gi` (tint),
//! `gc` (contrast), `gs` (saturation), `gv` (vibrance), `gl`, `gm`, `gg` (lift, gamma, gain as
//! `r,g,b`), `gtm` (tonemap: `none`, `aces`, `filmic`), `gvi` (vignette), `gss`, `gsh` (split
//! tone shadows and highlights as `r,g,b`) and `gsb` (split balance) set one value each. The
//! motion blur: `mbp=<preset>` starts from a named preset (`shutter::PRESETS`), then `mb` (on),
//! `mba` (shutter angle), `mbs` (samples) and `mbv` (velocity view) set one value each. The
//! camera feel: `cf` (on), `cfi` (intensity) and `cfh` (longest hit-stop in milliseconds). A
//! parameter the address leaves out keeps the scene manifest's value (or the default); one that
//! does not read keeps it too.
use crate::feel::FeelSettings;
use crate::grade;
use crate::shutter::{self, MAX_SAMPLES, ShutterSettings};
use crate::wire::{GradeSettings, TiltShiftSettings, Tonemap};

/// The tilt-shift's address parameters, in the order they are written.
pub const TILT_PARAMETERS: [&str; 7] = ["ts", "tsc", "tsh", "tsf", "tsb", "tsa", "tsx"];

/// The grade's address parameters, in the order they are written (the preset, `gp`, is read but
/// never written: the values say it all).
pub const GRADE_PARAMETERS: [&str; 14] = [
    "gx", "gt", "gi", "gc", "gs", "gv", "gl", "gm", "gg", "gtm", "gvi", "gss", "gsh", "gsb",
];

/// The grade's preset parameter.
pub const GRADE_PRESET_PARAMETER: &str = "gp";

/// Blend the stage controls with a film response. Explicit prints retain
/// their full strength. The everyday battle look preserves cooler stone
/// and shadow detail from the stage alongside the warm highlight roll-off.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilmPrint {
    pub fantasy: bool,
    pub strength: f32,
}

impl FilmPrint {
    pub fn read(get: impl Fn(&str) -> Option<String>) -> Self {
        let stock = get("film");
        let fantasy = stock.as_deref() == Some("fantasy");
        let default = match stock.as_deref() {
            Some("off" | "stage") => 0.,
            Some(_) => 1.,
            None => 0.62,
        };
        Self {
            fantasy,
            strength: number(get("filmMix")).unwrap_or(default).clamp(0., 1.),
        }
    }

    pub fn stock(self) -> &'static str {
        if self.fantasy { "fantasy" } else { "desert" }
    }

    pub fn query(self) -> [(&'static str, String); 2] {
        [
            ("film", self.stock().into()),
            ("filmMix", self.strength.to_string()),
        ]
    }
}

/// The motion blur's address parameters, in the order they are written.
pub const SHUTTER_PARAMETERS: [&str; 4] = ["mb", "mba", "mbs", "mbv"];

/// The motion blur's preset parameter.
pub const SHUTTER_PRESET_PARAMETER: &str = "mbp";

/// The camera feel's address parameters, in the order they are written.
pub const FEEL_PARAMETERS: [&str; 3] = ["cf", "cfi", "cfh"];

/// The camera feel's intensity and hit-stop ranges.
pub const FEEL_INTENSITY_RANGE: (f32, f32) = (0.0, 2.0);
pub const FEEL_HIT_STOP_RANGE_MS: (f32, f32) = (0.0, 160.0);

/// A finite number from `text`.
fn number(text: Option<String>) -> Option<f32> {
    text.and_then(|text| text.parse::<f32>().ok())
        .filter(|value| value.is_finite())
}

/// Three finite numbers from `r,g,b`.
fn triple(text: Option<String>) -> Option<[f32; 3]> {
    let values: Vec<f32> = text?
        .split(',')
        .map(|part| {
            part.trim()
                .parse::<f32>()
                .ok()
                .filter(|value| value.is_finite())
        })
        .collect::<Option<_>>()?;
    values.try_into().ok()
}

/// `base` with the tilt-shift parameters `get` finds in the address.
pub fn tilt_from_query(
    base: TiltShiftSettings,
    get: impl Fn(&str) -> Option<String>,
) -> TiltShiftSettings {
    let read = |key: &str| number(get(key));
    let flag = |key: &str| read(key).map(|value| value != 0.0);
    TiltShiftSettings {
        enabled: flag("ts").unwrap_or(base.enabled),
        centre: read("tsc").unwrap_or(base.centre),
        height: read("tsh").unwrap_or(base.height),
        feather: read("tsf").unwrap_or(base.feather),
        blur_px: read("tsb").unwrap_or(base.blur_px),
        angle_deg: read("tsa").unwrap_or(base.angle_deg),
        auto_focus: flag("tsx").unwrap_or(base.auto_focus),
    }
}

/// `settings` as address parameters, in `TILT_PARAMETERS` order.
pub fn tilt_query(settings: &TiltShiftSettings) -> Vec<(&'static str, String)> {
    let flag = |on: bool| if on { "1" } else { "0" }.to_owned();
    let values = [
        flag(settings.enabled),
        settings.centre.to_string(),
        settings.height.to_string(),
        settings.feather.to_string(),
        settings.blur_px.to_string(),
        settings.angle_deg.to_string(),
        flag(settings.auto_focus),
    ];
    TILT_PARAMETERS.into_iter().zip(values).collect()
}

/// `base` (or the preset `gp` names) with the grade parameters `get` finds in the address.
pub fn grade_from_query(
    base: GradeSettings,
    get: impl Fn(&str) -> Option<String>,
) -> GradeSettings {
    let base = get(GRADE_PRESET_PARAMETER)
        .and_then(|name| grade::preset(&name))
        .unwrap_or(base);
    let read = |key: &str| number(get(key));
    let colour = |key: &str| triple(get(key));
    GradeSettings {
        exposure_ev: read("gx").unwrap_or(base.exposure_ev),
        temperature: read("gt").unwrap_or(base.temperature),
        tint: read("gi").unwrap_or(base.tint),
        contrast: read("gc").unwrap_or(base.contrast),
        saturation: read("gs").unwrap_or(base.saturation),
        vibrance: read("gv").unwrap_or(base.vibrance),
        lift: colour("gl").unwrap_or(base.lift),
        gamma: colour("gm").unwrap_or(base.gamma),
        gain: colour("gg").unwrap_or(base.gain),
        tonemap: get("gtm")
            .and_then(|key| Tonemap::from_key(&key))
            .unwrap_or(base.tonemap),
        vignette: read("gvi").unwrap_or(base.vignette),
        split_shadows: colour("gss").unwrap_or(base.split_shadows),
        split_highlights: colour("gsh").unwrap_or(base.split_highlights),
        split_balance: read("gsb").unwrap_or(base.split_balance),
    }
}

/// `settings` as address parameters, in `GRADE_PARAMETERS` order.
pub fn grade_query(settings: &GradeSettings) -> Vec<(&'static str, String)> {
    let colour = |rgb: [f32; 3]| format!("{},{},{}", rgb[0], rgb[1], rgb[2]);
    let values = [
        settings.exposure_ev.to_string(),
        settings.temperature.to_string(),
        settings.tint.to_string(),
        settings.contrast.to_string(),
        settings.saturation.to_string(),
        settings.vibrance.to_string(),
        colour(settings.lift),
        colour(settings.gamma),
        colour(settings.gain),
        settings.tonemap.key().to_owned(),
        settings.vignette.to_string(),
        colour(settings.split_shadows),
        colour(settings.split_highlights),
        settings.split_balance.to_string(),
    ];
    GRADE_PARAMETERS.into_iter().zip(values).collect()
}

/// `base` (or the preset `mbp` names) with the motion-blur parameters `get` finds in the address.
pub fn shutter_from_query(
    base: ShutterSettings,
    get: impl Fn(&str) -> Option<String>,
) -> ShutterSettings {
    let base = get(SHUTTER_PRESET_PARAMETER)
        .and_then(|name| shutter::preset(&name))
        .unwrap_or(base);
    let read = |key: &str| number(get(key));
    let flag = |key: &str| read(key).map(|value| value != 0.0);
    ShutterSettings {
        enabled: flag("mb").unwrap_or(base.enabled),
        angle_deg: read("mba").map_or(base.angle_deg, |angle| angle.clamp(0.0, 360.0)),
        samples: read("mbs").map_or(base.samples, |samples| {
            (samples.round() as u32).clamp(4, MAX_SAMPLES)
        }),
        show_velocity: flag("mbv").unwrap_or(base.show_velocity),
    }
}

/// `settings` as address parameters, in `SHUTTER_PARAMETERS` order.
pub fn shutter_query(settings: &ShutterSettings) -> Vec<(&'static str, String)> {
    let flag = |on: bool| if on { "1" } else { "0" }.to_owned();
    let values = [
        flag(settings.enabled),
        settings.angle_deg.to_string(),
        settings.samples.to_string(),
        flag(settings.show_velocity),
    ];
    SHUTTER_PARAMETERS.into_iter().zip(values).collect()
}

/// `base` with the camera-feel parameters `get` finds in the address.
pub fn feel_from_query(base: FeelSettings, get: impl Fn(&str) -> Option<String>) -> FeelSettings {
    let read = |key: &str| number(get(key));
    let (least, most) = FEEL_INTENSITY_RANGE;
    let (shortest, longest) = FEEL_HIT_STOP_RANGE_MS;
    FeelSettings {
        enabled: read("cf").map_or(base.enabled, |value| value != 0.0),
        intensity: read("cfi").map_or(base.intensity, |value| value.clamp(least, most)),
        hit_stop_ms: read("cfh").map_or(base.hit_stop_ms, |value| value.clamp(shortest, longest)),
    }
}

/// `settings` as address parameters, in `FEEL_PARAMETERS` order.
pub fn feel_query(settings: &FeelSettings) -> Vec<(&'static str, String)> {
    let values = [
        if settings.enabled { "1" } else { "0" }.to_owned(),
        settings.intensity.to_string(),
        settings.hit_stop_ms.to_string(),
    ];
    FEEL_PARAMETERS.into_iter().zip(values).collect()
}
