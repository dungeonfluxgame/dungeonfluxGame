//! The tilt-shift look in the page address, so a look can be shared:
//! `?ts=1&tsc=0.55&tsh=0.2&tsf=0.15&tsb=12&tsa=0&tss=1.2&tsk=1&tsv=0&tsx=0`. A parameter the
//! address leaves out keeps the scene manifest's value (or the default); one that does not read
//! as a number keeps it too.
use crate::wire::TiltShiftSettings;

/// The address parameters, in the order they are written.
pub const TILT_PARAMETERS: [&str; 10] = [
    "ts", "tsc", "tsh", "tsf", "tsb", "tsa", "tss", "tsk", "tsv", "tsx",
];

/// `base` with the parameters `get` finds in the address.
pub fn tilt_from_query(
    base: TiltShiftSettings,
    get: impl Fn(&str) -> Option<String>,
) -> TiltShiftSettings {
    let number = |key: &str| {
        get(key)
            .and_then(|text| text.parse::<f32>().ok())
            .filter(|value| value.is_finite())
    };
    let flag = |key: &str| number(key).map(|value| value != 0.0);
    TiltShiftSettings {
        enabled: flag("ts").unwrap_or(base.enabled),
        centre: number("tsc").unwrap_or(base.centre),
        height: number("tsh").unwrap_or(base.height),
        feather: number("tsf").unwrap_or(base.feather),
        blur_px: number("tsb").unwrap_or(base.blur_px),
        angle_deg: number("tsa").unwrap_or(base.angle_deg),
        saturation: number("tss").unwrap_or(base.saturation),
        contrast: number("tsk").unwrap_or(base.contrast),
        vignette: number("tsv").unwrap_or(base.vignette),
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
        settings.saturation.to_string(),
        settings.contrast.to_string(),
        settings.vignette.to_string(),
        flag(settings.auto_focus),
    ];
    TILT_PARAMETERS.into_iter().zip(values).collect()
}
