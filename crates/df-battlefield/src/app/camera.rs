//! Automated camera director, shot planning (`PlannedShot`), subject selection, goal framing,
//! and camera settlement measurement.

mod compose;
mod drive;
mod goal;
mod subject;

use crate::camera::{FIELD_OF_VIEW, OrbitCamera};
use crate::follow::{self, Subject};
use crate::wire::{VfxLogEntry, VfxPhase};

use super::feel_entry;

/// What the camera films, for its `feel:camera` log lines.
/// The camera's goal as planned for a shot, kept while the shot lasts so the camera never searches
/// its turns again mid-shot (a walk step or its own glide would flip it round the table): its key
/// (the shot's, or `battle` for Home's overview), the view's aspect, how many figures stand and
/// lie when it is an overview, where its actor's feet stood (the goal follows a walker by that
/// much, its turn, tilt and distance held) and the pose.
pub(super) struct PlannedShot {
    // Captured at contact. Initiative can advance before the body settles.
    pub(super) fall_partner: Option<String>,
    /// The receiver's first frame after a physical flight. Ground dice must
    /// land here, not under the moving close-up camera.
    pub(super) receive: Option<follow::Pose>,
    // Entrance point and contact time, latched once at the incoming cut.
    pub(super) incoming: Option<([f32; 3], f64)>,
    pub(super) wide_launch: bool,
    // Fixed at the start of the shot. Never change sides during the crane.
    pub(super) arrival: Option<(follow::Pose, [f32; 3])>,
    pub(super) take: Option<follow::Take>,
    pub(super) start: follow::Pose,
    pub(super) since_ms: f64,
    pub(super) contact_ms: Option<f64>,
    pub(super) lens_from: [f32; 2],
    pub(super) key: String,
    pub(super) aspect: f32,
    pub(super) figures: (usize, usize),
    pub(super) feet: [f32; 3],
    pub(super) pose: follow::Pose,
}

impl PlannedShot {
    pub(super) fn sample(
        &self,
        camera: &mut OrbitCamera,
        feet: [f32; 3],
        now_ms: f64,
        glide: f32,
    ) -> follow::Pose {
        let elapsed = (now_ms - self.since_ms).max(0.);
        // The analytical critical spring stays in phase with the distance spring, even
        // when one of the two lenses is much longer than the other.
        let x = (elapsed as f32 * 0.006 / glide.max(0.001)).min(30.);
        let zoom = 1. - (1. + x) * (-x).exp();
        let mut pose = self.pose;
        let (mut fov, mut aperture) = (FIELD_OF_VIEW, 5.6);
        if let Some(take) = self.take {
            let t = take.shot_phase(elapsed, self.contact_ms.map(|at| now_ms - at));
            pose = take.drift(follow::Take::travel(self.start, self.pose, t), elapsed);
            fov = take.opening_fov(t);
            aperture = take.iris(t);
            if self.wide_launch
                && let Some(release) = self.contact_ms
            {
                // Open the 62 mm portrait to roughly 42 mm through release.
                // Keep the eye on the checked path while revealing the flight.
                let u = ((now_ms - release + 460.) / 550.).clamp(0., 1.) as f32;
                let reveal = u * u * (3. - 2. * u);
                fov *= 1. + 0.46 * reveal;
                aperture += 1.6 * reveal;
            }
            if take.impact_strength() > 0.
                && self.aspect >= 1.2
                && let Some(contact) = self.contact_ms
            {
                // Rack the zoom across contact, then return enough space for
                // the reaction and the next die. Headroom limits the crop.
                pose = take.impact_pose(pose, now_ms - contact);
                let punch = take.impact_zoom(now_ms - contact) * take.impact_strength();
                fov *= 1. - 0.16 * punch;
                aperture += 0.40 * punch;
            }
        }
        camera.fov = self.lens_from[0] + (fov - self.lens_from[0]) * zoom;
        camera.aperture = self.lens_from[1] + (aperture - self.lens_from[1]) * zoom;
        pose.target = std::array::from_fn(|axis| pose.target[axis] + feet[axis] - self.feet[axis]);
        pose
    }
}

pub(super) struct CameraShot {
    /// `<subject>/actor:<id>[/target:<id>]`.
    pub(super) key: String,
    pub(super) subject: Subject,
    pub(super) since_ms: f64,
    /// When its glide has settled and what the camera shows is measured.
    pub(super) settled_ms: f64,
    pub(super) measured: bool,
}

/// A `feel:camera` line for the effect log, on the stage's clock.
fn camera_entry(part: String, start: bool, at_ms: f64, duration_ms: f64) -> VfxLogEntry {
    feel_entry(
        "feel:camera",
        part,
        if start {
            VfxPhase::Start
        } else {
            VfxPhase::End
        },
        at_ms,
        duration_ms,
    )
}
