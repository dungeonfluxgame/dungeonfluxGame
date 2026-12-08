//! The tactical orbit camera: it looks down on the battle area; dragging orbits, the wheel zooms
//! and a right drag pans along the floor.
use countersplat_render::camera::{self, Mat4};

/// Vertical field of view, in radians.
const FIELD_OF_VIEW: f32 = 0.9;
const NEAR_M: f32 = 0.05;
/// Steepest and shallowest look down, in radians above the floor.
const PITCH_RANGE: (f32, f32) = (0.15, 1.5);
/// Orbit radians per dragged pixel.
const ORBIT_PER_PIXEL: f32 = 0.006;
/// Distance factor per wheel unit (one notch is about 100 units).
const ZOOM_PER_UNIT: f32 = 0.0012;
const DISTANCE_RANGE_M: (f32, f32) = (2.0, 400.0);

/// One frame's camera, as the renderers take it.
#[derive(Clone, Copy, Debug)]
pub struct CameraFrame {
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub view: Mat4,
    pub projection: Mat4,
    pub width: u32,
    pub height: u32,
    pub near: f32,
    pub far: f32,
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
}

/// A camera orbiting a point on the floor.
#[derive(Clone, Copy, Debug)]
pub struct OrbitCamera {
    target: [f32; 3],
    yaw: f32,
    pitch: f32,
    distance_m: f32,
    far_m: f32,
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
        }
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw -= dx * ORBIT_PER_PIXEL;
        self.pitch = (self.pitch + dy * ORBIT_PER_PIXEL).clamp(PITCH_RANGE.0, PITCH_RANGE.1);
    }

    pub fn zoom(&mut self, wheel: f32) {
        self.distance_m = (self.distance_m * (wheel * ZOOM_PER_UNIT).exp())
            .clamp(DISTANCE_RANGE_M.0, DISTANCE_RANGE_M.1);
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
        let eye = self.eye();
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
        }
    }
}
