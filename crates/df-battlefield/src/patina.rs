//! The picture's patina, kept free of the page so it is tested natively: the numbers the post
//! pass (`post.wgsl`'s `patina`) draws it from. Dust motes drift in the air between the camera
//! and the fight, larger and softer than the world's own dust (`vfx_stage`'s motes, small
//! sparks in the battle area that figures hide); soft shafts fan from the sun's side of the
//! screen; a fine film grain changes 24 times a second; a warm falloff darkens the edges, deeper
//! while the battle is paused. The motes, shafts and grain keep off the figures' boxes
//! (`focus::clear_of_figures`); the page's words, the dice tray and the pause screen are drawn
//! over the pass, so they stay clean. Each scene sets its own (`wire::PatinaSettings`).

use crate::focus::smoothstep;
use crate::follow::Pose;
use crate::wire::PatinaSettings;

/// How often the grain changes, a second.
pub const GRAIN_FPS: f32 = 24.0;
/// The grain's frames repeat after this many, so their noise keeps its precision.
const GRAIN_FRAMES: f32 = 4096.0;
/// How far the motes slide, in screen heights, for a radian the camera turns or tilts.
const TURN_PARALLAX: f32 = 0.6;
/// How far the motes slide for the look-at moving its own distance across the view.
const PAN_PARALLAX: f32 = 0.5;
/// Where the shafts fan from, above the screen's top, and how far to the side the sun can push it
/// (shares of the screen).
const SHAFT_ANCHOR_Y: f32 = -0.35;
const SHAFT_ANCHOR_SPREAD: f32 = 0.75;

/// The camera's sliding of the motes, kept across frames so a turn past a half circle does not
/// jump them.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Parallax {
    last: Option<Pose>,
    offset: [f32; 2],
}

impl Parallax {
    /// The motes' offset, in screen heights, with the camera now at `pose`.
    pub fn step(&mut self, pose: Pose) -> [f32; 2] {
        if let Some(last) = self.last {
            let turn = wrapped_angle(pose.yaw - last.yaw);
            let tilt = pose.pitch - last.pitch;
            let moved: [f32; 3] = std::array::from_fn(|axis| pose.target[axis] - last.target[axis]);
            let (sin_yaw, cos_yaw) = pose.yaw.sin_cos();
            let across = moved[0] * cos_yaw - moved[2] * sin_yaw;
            let distance = pose.distance_m.max(0.5);
            self.offset[0] += turn * TURN_PARALLAX + across / distance * PAN_PARALLAX;
            self.offset[1] -= tilt * TURN_PARALLAX + moved[1] / distance * PAN_PARALLAX;
        }
        self.last = Some(pose);
        self.offset
    }
}

/// `angle` brought into -π to π.
fn wrapped_angle(angle: f32) -> f32 {
    (angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

/// What the patina needs of this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PatinaFrame {
    /// The page's clock, in seconds (the patina drifts on while the battle is paused).
    pub time_s: f32,
    /// The camera.
    pub pose: Pose,
    /// The motes' offset (`Parallax::step`).
    pub parallax: [f32; 2],
    /// How far the pause screen has come in, 0 to 1.
    pub paused: f32,
}

/// Where the shafts fan from on the screen (shares from the top left, above the top) and how
/// strongly they show, for sunlight from `sun` seen by the camera at `pose`: strongest looking
/// toward the sun, faint with it behind the camera, none for a sun under the horizon.
pub fn shaft_source(sun: [f32; 3], pose: &Pose) -> ([f32; 2], f32) {
    let level = sun[0].hypot(sun[2]);
    if sun[1] <= 0.0 || level < 1e-4 {
        return ([0.5, SHAFT_ANCHOR_Y], if sun[1] > 0.0 { 1.0 } else { 0.0 });
    }
    let (sin_yaw, cos_yaw) = pose.yaw.sin_cos();
    let toward = [sun[0] / level, sun[2] / level];
    // The camera's right and forward on the floor (`Pose::basis`).
    let across = toward[0] * cos_yaw - toward[1] * sin_yaw;
    let ahead = -(toward[0] * sin_yaw + toward[1] * cos_yaw);
    let facing = 0.35 + 0.65 * smoothstep(-0.5, 0.9, ahead);
    ([0.5 + SHAFT_ANCHOR_SPREAD * across, SHAFT_ANCHOR_Y], facing)
}

/// The post pass's four patina numbers, as `post.wgsl` reads them: amounts (dust, shafts,
/// grain, falloff; all 0 when the patina is off), the light (shaft source, its strength, a mote's
/// size in pixels on a 1080-line screen), the edge (tint, the pause's deeper falloff) and the time
/// (seconds, the motes' offset, the grain's frame).
pub fn uniform(settings: &PatinaSettings, frame: &PatinaFrame) -> [[f32; 4]; 4] {
    let on = if settings.enabled { 1.0 } else { 0.0 };
    let (anchor, facing) = shaft_source(settings.sun, &frame.pose);
    let grain_frame = (frame.time_s * GRAIN_FPS).floor().rem_euclid(GRAIN_FRAMES);
    [
        [
            settings.dust.max(0.0) * on,
            settings.rays.max(0.0) * on,
            settings.grain.max(0.0) * on,
            settings.vignette.clamp(0.0, 1.0) * on,
        ],
        [anchor[0], anchor[1], facing, settings.dust_px.max(0.0)],
        [
            settings.edge_tint[0],
            settings.edge_tint[1],
            settings.edge_tint[2],
            settings.pause_vignette.max(0.0) * frame.paused.clamp(0.0, 1.0) * on,
        ],
        [
            frame.time_s,
            frame.parallax[0],
            frame.parallax[1],
            grain_frame,
        ],
    ]
}

/// The patina's log part: `on|off/dust:/rays:/grain:/vignette:`.
pub fn log_part(settings: &PatinaSettings) -> String {
    format!(
        "{}/dust:{:.2}/rays:{:.2}/grain:{:.3}/vignette:{:.2}",
        if settings.enabled { "on" } else { "off" },
        settings.dust,
        settings.rays,
        settings.grain,
        settings.vignette
    )
}
