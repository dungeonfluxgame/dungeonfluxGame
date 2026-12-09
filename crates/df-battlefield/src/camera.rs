//! The tactical orbit camera: it looks down on the battle area; dragging orbits, the wheel zooms
//! and a right drag pans along the floor. The follow (`App`) glides its pose (`follow::Pose`). It
//! never goes below its lowest eye height (above the floor, and above the roof cutaway's cut while
//! that is on), and its distance stays within its range.
use countersplat_render::camera::{self, Mat4};

use crate::feel::Feel;

/// Vertical field of view, in radians.
/// The vertical field of view, in radians.
pub const FIELD_OF_VIEW: f32 = 0.9;
const NEAR_M: f32 = 0.05;
/// Steepest and shallowest look down, in radians above the floor.
const PITCH_RANGE: (f32, f32) = (0.15, 1.5);
/// Orbit radians per dragged pixel.
const ORBIT_PER_PIXEL: f32 = 0.006;
/// Distance factor per wheel unit (one notch is about 100 units).
const ZOOM_PER_UNIT: f32 = 0.0012;
const DISTANCE_RANGE_M: (f32, f32) = (2.0, 400.0);

/// One frame's camera, as the renderers take it.
#[derive(Debug, Clone, Copy)]
pub struct CameraFrame {
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub view: Mat4,
    pub projection: Mat4,
    pub width: u32,
    pub height: u32,
    pub near: f32,
    pub far: f32,
    /// The lowest the eye may be (above the floor and the roof cutaway's cut), in world metres.
    pub lowest_eye_m: f32,
}

impl CameraFrame {
    /// The screen position in CSS pixels of world point `point` for a page `css_width` by
    /// `css_height`; `None` behind the camera.
    pub fn project(&self, point: [f32; 3], css_width: f32, css_height: f32) -> Option<[f32; 2]> {
        let clip = camera::mul(&self.projection, &self.view);
        let x = clip[0] * point[0] + clip[4] * point[1] + clip[8] * point[2] + clip[12];
        let y = clip[1] * point[0] + clip[5] * point[1] + clip[9] * point[2] + clip[13];
        let w = clip[3] * point[0] + clip[7] * point[1] + clip[11] * point[2] + clip[15];
        if w <= NEAR_M {
            return None;
        }
        Some([
            (x / w * 0.5 + 0.5) * css_width,
            (0.5 - y / w * 0.5) * css_height,
        ])
    }

    /// The view-projection matrix.
    pub fn view_projection(&self) -> Mat4 {
        camera::mul(&self.projection, &self.view)
    }

    /// This frame moved by the camera's `feel`: leaned into a two-shot (turned to it, closer
    /// and lower), dollied along its view, shifted across it and over the floor, rolled about it
    /// and its field of view widened.
    pub fn felt(&self, feel: &Feel) -> Self {
        if *feel == Feel::STILL {
            return *self;
        }
        let aspect = self.width.max(1) as f32 / self.height.max(1) as f32;
        let (framed, back) = match feel.shot {
            Some(shot) => crate::follow::lean_into(
                &shot,
                (self.eye, self.target),
                FIELD_OF_VIEW,
                aspect,
                self.lowest_eye_m,
            ),
            None => (
                self.target,
                std::array::from_fn(|axis| self.eye[axis] - self.target[axis]),
            ),
        };
        let distance = length(back).max(1e-3);
        let forward = back.map(|value| -value / distance);
        let right = normalized(cross(forward, [0.0, 1.0, 0.0])).unwrap_or([1.0, 0.0, 0.0]);
        let up = cross(right, forward);
        let shift: [f32; 3] = std::array::from_fn(|axis| {
            (right[axis] * feel.shift[0] + up[axis] * feel.shift[1]) * distance
        });
        let nudge = [feel.nudge[0] * distance, 0.0, feel.nudge[1] * distance];
        let target: [f32; 3] = std::array::from_fn(|axis| framed[axis] + shift[axis] + nudge[axis]);
        let eye: [f32; 3] =
            std::array::from_fn(|axis| target[axis] + back[axis] * feel.distance_scale);
        let (sin, cos) = feel.roll.sin_cos();
        let rolled: [f32; 3] = std::array::from_fn(|axis| up[axis] * cos + right[axis] * sin);
        Self {
            eye,
            target,
            view: camera::look_at(eye, target, rolled),
            projection: camera::perspective(
                FIELD_OF_VIEW * feel.view_scale,
                aspect,
                self.near,
                self.far,
            ),
            ..*self
        }
    }
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn length(v: [f32; 3]) -> f32 {
    v.iter().map(|value| value * value).sum::<f32>().sqrt()
}

fn normalized(v: [f32; 3]) -> Option<[f32; 3]> {
    let length = length(v);
    (length > 1e-5).then(|| v.map(|value| value / length))
}

/// A camera orbiting a point on the floor.
#[derive(Debug, Clone, Copy)]
pub struct OrbitCamera {
    target: [f32; 3],
    yaw: f32,
    pitch: f32,
    distance_m: f32,
    far_m: f32,
    /// The nearest and farthest the camera may be from its target.
    distance_range_m: (f32, f32),
    /// The lowest the eye may be, in world metres.
    lowest_eye_m: f32,
}

impl OrbitCamera {
    /// Looks at `target` from `distance_m` away, steeply down; `far_m` bounds the view depth.
    pub fn new(target: [f32; 3], distance_m: f32, far_m: f32) -> Self {
        Self {
            target,
            yaw: 0.6,
            pitch: 0.95,
            distance_m: distance_m.clamp(DISTANCE_RANGE_M.0, DISTANCE_RANGE_M.1),
            far_m,
            distance_range_m: DISTANCE_RANGE_M,
            lowest_eye_m: f32::NEG_INFINITY,
        }
    }

    pub fn target(&self) -> [f32; 3] {
        self.target
    }

    pub fn set_distance_m(&mut self, distance_m: f32) {
        self.distance_m = distance_m.clamp(self.distance_range_m.0, self.distance_range_m.1);
    }

    /// Bounds the distance to `nearest_m..=farthest_m` from now on.
    /// Where it stands: look-at point, distance, turn and tilt (the follow's `Pose`).
    pub fn pose(&self) -> crate::follow::Pose {
        crate::follow::Pose {
            target: self.target,
            distance_m: self.distance_m,
            yaw: self.yaw,
            pitch: self.pitch,
        }
    }

    /// Stands it at `pose`, its distance and tilt kept within their ranges.
    pub fn set_pose(&mut self, pose: crate::follow::Pose) {
        self.target = pose.target;
        self.yaw = pose.yaw;
        self.pitch = pose.pitch.clamp(PITCH_RANGE.0, PITCH_RANGE.1);
        self.set_distance_m(pose.distance_m);
    }

    pub fn set_distance_range(&mut self, nearest_m: f32, farthest_m: f32) {
        self.distance_range_m = (nearest_m, farthest_m.max(nearest_m));
        self.set_distance_m(self.distance_m);
    }

    /// Keeps the eye at or above `lowest_eye_m` from now on.
    pub fn set_lowest_eye(&mut self, lowest_eye_m: f32) {
        self.lowest_eye_m = lowest_eye_m;
    }

    /// The distance at which a sphere of `radius_m` round the target fits a view `aspect` wide.
    pub fn fit_distance(&self, radius_m: f32, aspect: f32) -> f32 {
        crate::follow::fit_distance(radius_m, FIELD_OF_VIEW, aspect)
    }

    /// The pitch that keeps the eye at or above its lowest height: steeper when needed, and
    /// further back when even the steepest pitch is too low.
    fn limited(&self) -> Self {
        let mut camera = *self;
        let rise = camera.lowest_eye_m - camera.target[1];
        if camera.distance_m * camera.pitch.sin() >= rise {
            return camera;
        }
        let steepest = PITCH_RANGE.1;
        if camera.distance_m * steepest.sin() < rise {
            camera.distance_m = (rise / steepest.sin()).min(camera.distance_range_m.1);
        }
        camera.pitch = (rise / camera.distance_m)
            .clamp(-1.0, 1.0)
            .asin()
            .clamp(camera.pitch, steepest);
        camera
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw -= dx * ORBIT_PER_PIXEL;
        self.pitch = (self.pitch + dy * ORBIT_PER_PIXEL).clamp(PITCH_RANGE.0, PITCH_RANGE.1);
    }

    pub fn zoom(&mut self, wheel: f32) {
        self.set_distance_m(self.distance_m * (wheel * ZOOM_PER_UNIT).exp());
    }

    /// Moves the target along the floor by a drag of (`dx`, `dy`) pixels on a view `height` tall.
    pub fn pan(&mut self, dx: f32, dy: f32, height: f32) {
        let metres_per_pixel =
            self.distance_m * (FIELD_OF_VIEW * 0.5).tan() * 2.0 / height.max(1.0);
        let (sin, cos) = self.yaw.sin_cos();
        // Screen right and screen up projected onto the floor.
        let right = [cos, 0.0, -sin];
        let forward = [-sin, 0.0, -cos];
        for axis in 0..3 {
            self.target[axis] += (-dx * right[axis] + dy * forward[axis]) * metres_per_pixel;
        }
    }

    fn eye(&self) -> [f32; 3] {
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        [
            self.target[0] + self.distance_m * cos_pitch * sin_yaw,
            self.target[1] + self.distance_m * sin_pitch,
            self.target[2] + self.distance_m * cos_pitch * cos_yaw,
        ]
    }

    /// This frame's matrices for a view `width` by `height` pixels.
    pub fn frame(&self, width: u32, height: u32) -> CameraFrame {
        let limited = self.limited();
        let eye = limited.eye();
        let aspect = width.max(1) as f32 / height.max(1) as f32;
        CameraFrame {
            eye,
            target: self.target,
            view: camera::look_at(eye, self.target, [0.0, 1.0, 0.0]),
            projection: camera::perspective(FIELD_OF_VIEW, aspect, NEAR_M, self.far_m),
            width,
            height,
            near: NEAR_M,
            far: self.far_m,
            lowest_eye_m: self.lowest_eye_m,
        }
    }
}
