use serde::{Deserialize, Serialize};

use super::AudioMix;

/// The look of a scene (`assets/battle/scenes/<id>.json`, `resources.battle`): its roof cutaway
/// and post-processing. Missing settings take the page's defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneView {
    pub scene_id: String,
    /// Whether the encounter takes place outside. Unclassified scenes
    /// stay quiet at initiative, including older replay data.
    #[serde(default)]
    pub outdoors: bool,
    pub cutaway: Option<CutawaySettings>,
    pub tilt_shift: Option<TiltShiftSettings>,
    /// The colour grade (`post.grade`).
    pub grade: Option<GradeSettings>,
    /// The picture's patina (`post.patina`).
    #[serde(default)]
    pub patina: Option<PatinaSettings>,
    /// The camera's follow (`camera.follow`).
    pub follow: Option<FollowSettings>,
    /// The scene's ambience set in the sound library (`audio.ambience`).
    #[serde(default)]
    pub ambience: Option<String>,
    /// The scene's sound mix (`audio.mix`).
    #[serde(default)]
    pub mix: Option<AudioMix>,
    /// The dust the walkers kick up (`footsteps`).
    #[serde(default)]
    pub footsteps: Option<FootstepSettings>,
}

/// The dust figures kick up as they walk (`footsteps`): `strength` from 0 (none) to 1 (bare
/// earth), about half on grass.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct FootstepSettings {
    pub strength: f32,
}

impl Default for FootstepSettings {
    fn default() -> Self {
        Self { strength: 1.0 }
    }
}

/// The camera following the fight: it glides to frame the active combatant with its target or
/// destination, and a manual camera move suspends it for a while.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FollowSettings {
    pub enabled: bool,
    /// About how long a glide to a new framing takes, in seconds.
    pub glide_s: f32,
    /// How long after a manual camera move the follow resumes, in seconds.
    pub resume_s: f32,
    /// Room kept round the framed combatants, in metres.
    pub margin_m: f32,
}

impl Default for FollowSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            glide_s: 0.8,
            resume_s: 4.0,
            margin_m: 2.0,
        }
    }
}

/// The roof cutaway: splats higher than `clip_height_m` above the grid's floor are cut over the
/// grid and `margin_m` round it. A development option, off unless `on` (C toggles it with the
/// tool panels): the view cutaway (`view_cut`) is how the camera sees the fight, and the ruins
/// above it stay.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CutawaySettings {
    pub clip_height_m: f32,
    pub margin_m: f32,
    #[serde(default)]
    pub on: bool,
}

impl Default for CutawaySettings {
    fn default() -> Self {
        Self {
            clip_height_m: 2.0,
            margin_m: 1.5,
            on: false,
        }
    }
}

/// The tilt-shift (miniature) look: a sharp band across the screen, blurred more with distance
/// above and below it. Lengths are shares of the screen height.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TiltShiftSettings {
    pub enabled: bool,
    /// The band's centre, from the top (0) to the bottom (1).
    pub centre: f32,
    /// The sharp band's height.
    pub height: f32,
    /// How far past the band the blur takes to reach its most.
    pub feather: f32,
    /// The most blur, as a radius in screen pixels.
    pub blur_px: f32,
    /// The band's angle in degrees; 0 is level.
    pub angle_deg: f32,
    /// Whether the band follows the active combatant.
    pub auto_focus: bool,
}

impl Default for TiltShiftSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            centre: 0.55,
            height: 0.2,
            feather: 0.15,
            blur_px: 12.0,
            angle_deg: 0.0,
            auto_focus: false,
        }
    }
}

/// The colour grade of the picture, worked in linear light before the screen's sRGB encoding
/// (`post.grade` in a scene manifest). The default is the battlefield's own grade; the
/// identity grade is `GradeSettings::NEUTRAL`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GradeSettings {
    /// Exposure in stops; 0 leaves the brightness as it is.
    pub exposure_ev: f32,
    /// White balance: below 0 cools, above 0 warms (-100 to 100).
    pub temperature: f32,
    /// White balance: below 0 toward green, above 0 toward magenta (-100 to 100).
    pub tint: f32,
    /// Contrast about middle grey; 1 leaves it as it is.
    pub contrast: f32,
    /// 1 leaves the colours as they are; 0 is grey.
    pub saturation: f32,
    /// Saturation added to the dull colours more than the vivid ones; 0 adds none.
    pub vibrance: f32,
    /// Shadows: added toward black, per channel; 0 leaves them.
    pub lift: [f32; 3],
    /// Midtones: a power per channel; 1 leaves them.
    pub gamma: [f32; 3],
    /// Highlights: a gain per channel; 1 leaves them.
    pub gain: [f32; 3],
    pub tonemap: Tonemap,
    /// How much the corners darken, from 0.
    pub vignette: f32,
    /// Split tone: the shadows' and the highlights' tint (1, 1, 1 leaves them), and where the
    /// split lies (below 0 toward the shadows' tint, above 0 toward the highlights').
    pub split_shadows: [f32; 3],
    pub split_highlights: [f32; 3],
    pub split_balance: f32,
}

impl GradeSettings {
    /// The grade that leaves the picture as it is.
    pub const NEUTRAL: Self = Self {
        exposure_ev: 0.0,
        temperature: 0.0,
        tint: 0.0,
        contrast: 1.0,
        saturation: 1.0,
        vibrance: 0.0,
        lift: [0.0; 3],
        gamma: [1.0; 3],
        gain: [1.0; 3],
        tonemap: Tonemap::None,
        vignette: 0.0,
        split_shadows: [1.0; 3],
        split_highlights: [1.0; 3],
        split_balance: 0.0,
    };
}

impl Default for GradeSettings {
    /// The battlefield's grade: the ACES curve keeps the lit floor from clipping, a touch cooler
    /// and a little more contrast so the blue and red figures stand off the warm splats, blacks
    /// kept black (a lift shows as haze), cool shadows, warm highlights and a vignette that
    /// draws the eye to the middle of the fight.
    fn default() -> Self {
        Self {
            exposure_ev: 0.0,
            temperature: -6.0,
            tint: 0.0,
            contrast: 1.12,
            saturation: 1.0,
            vibrance: 0.15,
            lift: [0.0; 3],
            gamma: [1.0; 3],
            gain: [1.0; 3],
            tonemap: Tonemap::Aces,
            vignette: 0.0,
            split_shadows: [0.99, 1.0, 1.01],
            split_highlights: [1.03, 1.0, 0.97],
            split_balance: 0.0,
        }
    }
}

/// The picture's patina (`post.patina`), drawn in the post pass over the scene and under the
/// page's words: dust motes drifting in the light, soft shafts from the sun's side, a fine film
/// grain and a warm lens falloff at the edges. Each amount is 0 (none) to about 1; the motes,
/// shafts and grain stay off the figures (`focus::clear_of_figures`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PatinaSettings {
    pub enabled: bool,
    /// How many motes drift and how brightly they catch the light.
    pub dust: f32,
    /// A near mote's size on a 1080-line screen, in pixels (far ones are smaller).
    pub dust_px: f32,
    /// The light shafts' strength.
    pub rays: f32,
    /// The direction the sunlight comes from, in the level's space (toward the sun).
    pub sun: [f32; 3],
    /// The film grain's strength, as a share of a mid-grey.
    pub grain: f32,
    /// The lens falloff toward the corners, and its tint there (linear RGB gains).
    pub vignette: f32,
    pub edge_tint: [f32; 3],
    /// How much a pause deepens the falloff.
    pub pause_vignette: f32,
}

impl Default for PatinaSettings {
    /// A light patina: a few motes, no shafts, faint grain and a warm edge.
    fn default() -> Self {
        Self {
            enabled: true,
            dust: 0.5,
            dust_px: 5.0,
            rays: 0.0,
            sun: [-0.4, 0.8, -0.45],
            grain: 0.03,
            vignette: 0.2,
            edge_tint: [1.0, 0.88, 0.74],
            pause_vignette: 0.35,
        }
    }
}

/// The curve that brings the scene's light into the screen's range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tonemap {
    /// Clips at white.
    #[default]
    None,
    /// The fitted ACES reference and output transforms (Stephen Hill's fit).
    Aces,
    /// John Hable's filmic curve.
    Filmic,
}

impl Tonemap {
    pub const ALL: [Self; 3] = [Self::None, Self::Aces, Self::Filmic];

    /// Its name in the address and the manifest.
    pub fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Aces => "aces",
            Self::Filmic => "filmic",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tonemap| tonemap.key() == key)
    }

    /// Its name in the settings panel.
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None (clip)",
            Self::Aces => "ACES (fitted)",
            Self::Filmic => "Filmic (Hable)",
        }
    }
}
