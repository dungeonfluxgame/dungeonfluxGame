//! The camera motion blur's settings, its named presets and the share of a frame's motion the
//! blur spans, kept free of the page so they are tested natively. The blur itself runs in the
//! motion-blur pass (`motion_blur`).

/// The most samples the blur takes along each pixel's motion.
pub const MAX_SAMPLES: u32 = 32;

/// The motion blur: a film camera's rotary shutter, open `angle_deg` of each 360° frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShutterSettings {
    pub enabled: bool,
    /// 0 to 360: 180 is the film look, smaller is crisper, larger smears.
    pub angle_deg: f32,
    /// Samples along each pixel's motion, 4 to `MAX_SAMPLES`.
    pub samples: u32,
    /// Shows the velocity buffer instead of the picture.
    pub show_velocity: bool,
}

impl Default for ShutterSettings {
    /// The film look: a 180° shutter.
    fn default() -> Self {
        Self {
            enabled: true,
            angle_deg: 180.0,
            samples: 12,
            show_velocity: false,
        }
    }
}

/// The named presets, by key, with the label the panel shows.
pub const PRESETS: [(&str, &str); 4] = [
    ("film", "Film 180° (default)"),
    ("crisp", "Crisp action 90°"),
    ("dreamy", "Dreamy 270°"),
    ("off", "Off"),
];

/// The preset named `key`.
pub fn preset(key: &str) -> Option<ShutterSettings> {
    let film = ShutterSettings::default();
    Some(match key {
        "film" => film,
        "crisp" => ShutterSettings {
            angle_deg: 90.0,
            ..film
        },
        "dreamy" => ShutterSettings {
            angle_deg: 270.0,
            ..film
        },
        "off" => ShutterSettings {
            enabled: false,
            ..film
        },
        _ => return None,
    })
}

impl ShutterSettings {
    /// The share of one displayed frame's motion the blur spans for a frame drawn `elapsed_ms`
    /// after the last, when the frame-rate lock shows a frame every `interval_ms` (none: every
    /// frame drawn is shown). The velocity buffer holds the motion since the last frame drawn;
    /// scaled by the paced interval over the time that really passed, it is the motion of one
    /// displayed frame, of which the shutter is open `angle_deg / 360`. 0 when the blur is off.
    pub fn exposure_share(&self, interval_ms: Option<f64>, elapsed_ms: f64) -> f32 {
        if !self.enabled {
            return 0.0;
        }
        let open = self.angle_deg.clamp(0.0, 360.0) / 360.0;
        let frames = match interval_ms {
            Some(interval_ms) if elapsed_ms > 0.0 => (interval_ms / elapsed_ms).min(1.0) as f32,
            _ => 1.0,
        };
        open * frames
    }

    /// Whether the motion-blur pass runs: the blur is on with the shutter open, or the velocity
    /// buffer is shown.
    pub fn active(&self) -> bool {
        (self.enabled && self.angle_deg > 0.0) || self.show_velocity
    }
}
