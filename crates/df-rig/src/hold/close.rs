//! Closing a measured hand around a handle ([`HandMeasure::close`]). The rigs have no finger
//! bones, so the fingers are closed by reshaping their skin in the bind pose: every slice of
//! the fingers keeps its length, width and thickness and is wound onto a circle about the
//! handle. The skin then carries the closed hand through any pose. A [`ClosedHand`] holds the
//! vertices it moved, as they were and as they are, so a renderer writes them once when the
//! weapon is taken and puts them back when it is let go.
use std::f32::consts::PI;

use crate::error::{HoldCause, RigError};
use crate::math::{Quat, Vec3};
use crate::rig::SkinnedMesh;
use crate::solver::ArmSide;

use super::invalid;
use super::measure::{FINGER_BINS, HandMeasure, palm_side_up};

/// Skin to handle, in metres.
const FINGER_GAP_M: f32 = 0.002;
/// The most a finger winds about the handle, in radians.
const MAXIMUM_SWEEP_RAD: f32 = 1.3 * PI;
/// The most of the wound circle's radius a vertex may lie toward the handle's middle.
const MAXIMUM_DEPTH_SHARE: f32 = 0.85;

/// A hand closed on a handle: the edits to the model's bind-pose skin (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct ClosedHand {
    /// Which hand it is.
    pub side: ArmSide,
    /// The radius of the handle the fingers close on, in metres.
    pub handle_radius_m: f32,
    /// The handle's middle in the hand bone's own frame and units: where the gripped point of
    /// what is held goes.
    pub handle_middle: Vec3,
    /// Every mesh vertex of the fingers.
    pub vertices: Vec<ClosedVertex>,
}

/// One moved vertex of a [`ClosedHand`], in the model's own bind space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClosedVertex {
    /// Its index in [`SkinnedMesh::positions`].
    pub index: u32,
    /// Its place with the hand closed.
    pub position: [f32; 3],
    /// Its normal with the hand closed.
    pub normal: [f32; 3],
    /// Its place as the model has it.
    pub open_position: [f32; 3],
    /// Its normal as the model has it.
    pub open_normal: [f32; 3],
}

impl ClosedVertex {
    /// Its place and normal with the hand closed `amount` of the way: 0 (or less) open as the
    /// model has it, 1 (or more) closed, each exactly; between, a straight blend of the two,
    /// the normal brought back to unit length.
    #[must_use]
    pub fn at(&self, amount: f32) -> ([f32; 3], [f32; 3]) {
        if amount.is_nan() || amount <= 0.0 {
            return (self.open_position, self.open_normal);
        }
        if amount >= 1.0 {
            return (self.position, self.normal);
        }
        let mix = |open: [f32; 3], closed: [f32; 3]| {
            Vec3::from_array(open).lerp(Vec3::from_array(closed), amount)
        };
        let normal = mix(self.open_normal, self.normal);
        (
            mix(self.open_position, self.position).to_array(),
            normal.normalized().unwrap_or(normal).to_array(),
        )
    }
}

impl ClosedHand {
    /// Writes the closed fingers into `mesh` (the measured model's, or a copy of it). A vertex
    /// the mesh lacks is skipped.
    pub fn apply(&self, mesh: &mut SkinnedMesh) {
        for vertex in &self.vertices {
            write(mesh, vertex.index, vertex.position, vertex.normal);
        }
    }

    /// Writes the fingers into `mesh` closed `amount` of the way ([`ClosedVertex::at`]): how
    /// an off hand takes or leaves its grip by degrees ([`crate::OffHandOutcome::closed_share`]).
    pub fn apply_amount(&self, mesh: &mut SkinnedMesh, amount: f32) {
        for vertex in &self.vertices {
            let (position, normal) = vertex.at(amount);
            write(mesh, vertex.index, position, normal);
        }
    }

    /// Puts the fingers in `mesh` back as the model has them, exactly.
    pub fn undo(&self, mesh: &mut SkinnedMesh) {
        for vertex in &self.vertices {
            write(mesh, vertex.index, vertex.open_position, vertex.open_normal);
        }
    }
}

fn write(mesh: &mut SkinnedMesh, index: u32, position: [f32; 3], normal: [f32; 3]) {
    let slots = (
        mesh.positions.get_mut(index as usize),
        mesh.normals.get_mut(index as usize),
    );
    if let (Some(position_slot), Some(normal_slot)) = slots {
        *position_slot = position;
        *normal_slot = normal;
    }
}

/// The frame the fingers wind in, in the hand bone's frame in metres.
struct Winding {
    /// The radius of the circle the fingers' middle line is wound onto.
    wound_m: f32,
    /// The middle line at the knuckles, its heading there, and the palm's side there.
    root: Vec3,
    first: Vec3,
    up: Vec3,
}

impl HandMeasure {
    fn winding(&self, handle_radius_m: f32) -> Winding {
        let first = self.line.heading[0];
        Winding {
            wound_m: handle_radius_m + FINGER_GAP_M + self.finger_thickness_m / 2.0,
            root: self.line.middle[0] - first * self.line.run_m[0],
            first,
            up: palm_side_up(self.across, first, self.palm),
        }
    }

    /// Where a handle `handle_radius_m` thick lies when the fingers close on it: its middle,
    /// in the hand bone's frame in metres.
    pub fn handle_middle_m(&self, handle_radius_m: f32) -> Vec3 {
        let winding = self.winding(handle_radius_m);
        let aside = self.fingers_middle_m + (self.line.middle[0] - winding.root).dot(self.across);
        winding.root + winding.up * winding.wound_m + self.across * aside
    }

    /// Where the vertex at `place`, read against slice `bin`, goes, and the turn it took: its
    /// length along the fingers becomes a turn about the handle, its depth and side stay.
    fn wind(&self, winding: &Winding, place: Vec3, bin: usize) -> (Vec3, f32) {
        let line = &self.line;
        let off = place - line.middle[bin];
        let along = line.run_m[bin] + off.dot(line.heading[bin]);
        let up = palm_side_up(self.across, line.heading[bin], self.palm);
        let depth = off.dot(up).min(MAXIMUM_DEPTH_SHARE * winding.wound_m);
        let aside = off.dot(self.across) + (line.middle[0] - winding.root).dot(self.across);
        let sweep = (along.max(0.0) / winding.wound_m).min(MAXIMUM_SWEEP_RAD);
        let (sin, cos) = sweep.sin_cos();
        let radius = winding.wound_m - depth;
        let wound = winding.root
            + winding.first * (along.min(0.0) + radius * sin)
            + winding.up * (winding.wound_m - radius * cos)
            + self.across * aside;
        (wound, sweep)
    }

    /// Closes the fingers around a handle of radius `handle_radius_m` (metres) lying across
    /// the palm at the knuckles. Only finger vertices move; the palm, the thumb and everything
    /// else the hand bone carries stay as they are.
    ///
    /// Errors: [`RigError::InvalidHold`] with [`HoldCause::InvalidSize`] for a radius that is
    /// not finite and positive.
    pub fn close(&self, handle_radius_m: f32) -> Result<ClosedHand, RigError> {
        if !(handle_radius_m.is_finite() && handle_radius_m > 0.0) {
            return Err(invalid(HoldCause::InvalidSize));
        }
        let winding = self.winding(handle_radius_m);
        let line = &self.line;
        // The side the fingers turn to about `across` as they close.
        let turn_side = winding.first.cross(winding.up).dot(self.across).signum();
        let vertices = self
            .fingers
            .iter()
            .map(|finger| {
                let place = self
                    .to_bone
                    .transform_point(Vec3::from_array(finger.position));
                // Between two slices' middles, a share of each slice's answer.
                let along = ((finger.walk_m - line.knuckle_m) / line.step_m - 0.5).max(0.0);
                // A slice of the walk: the cast drops the fraction of a number not negative.
                let bin = (along as usize).min(FINGER_BINS - 1);
                let next = (bin + 1).min(FINGER_BINS - 1);
                let share = (along - bin as f32).min(1.0);
                let (one, sweep_one) = self.wind(&winding, place, bin);
                let (two, sweep_two) = self.wind(&winding, place, next);
                let sweep = sweep_one + (sweep_two - sweep_one) * share;
                let lean = line.heading[bin]
                    .dot(winding.up)
                    .atan2(line.heading[bin].dot(winding.first));
                // The skin there turned from its slice's heading to the wound one, about the
                // handle's line.
                let turn = Quat::from_axis_angle(self.across, (sweep - lean) * turn_side);
                let normal = self
                    .to_bone
                    .transform_vector(Vec3::from_array(finger.normal));
                let normal = normal
                    .normalized()
                    .map(|normal| self.from_bone.transform_vector(turn.rotate(normal)))
                    .and_then(Vec3::normalized)
                    .map_or(finger.normal, Vec3::to_array);
                ClosedVertex {
                    index: finger.index,
                    position: self
                        .from_bone
                        .transform_point(one.lerp(two, share))
                        .to_array(),
                    normal,
                    open_position: finger.position,
                    open_normal: finger.normal,
                }
            })
            .collect();
        Ok(ClosedHand {
            side: self.side,
            handle_radius_m,
            handle_middle: self.handle_middle_m(handle_radius_m) * (1.0 / self.bone_unit_m),
            vertices,
        })
    }
}
