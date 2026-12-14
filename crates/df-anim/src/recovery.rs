//! Handing a body back from a ragdoll to its animation: which get-up fits how it came to rest,
//! and where the figure must stand and face for that get-up to start where the body lies.
//!
//! A ragdoll leaves the body anywhere near the figure's origin, lying any way round. A get-up
//! clip starts lying one way: face down with the head toward the figure's front, or face up
//! with it toward the rear. [`RagdollRecovery::plan`] picks the get-up by which way the chest
//! faces, and gives the origin and heading that line the figure up under the body, with the
//! settled pose re-expressed from there. The caller moves the figure, then starts the get-up
//! from that pose with [`MotionMachine::act_from_pose`](crate::MotionMachine::act_from_pose):
//! the get-up's entry blend carries the sprawled limbs into its lying pose, and the clip brings
//! the body up to the guard.
use df_rig::{Quat, StandardBone, StandardPose, Vec3};

use crate::body::BodyProportions;
use crate::combat::{CombatCatalog, CombatMove};

/// How a figure gets up from where a ragdoll came to rest (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct RagdollRecovery {
    /// The get-up that starts lying as the body lies.
    pub get_up: CombatMove,
    /// Where the figure's origin must move to, in hip heights along the x and z of the frame
    /// the settled pose was given in (its y is 0: the caller keeps the figure on its ground).
    pub origin: Vec3,
    /// How far the figure must turn about the vertical from that frame, in radians (positive
    /// turns its front toward its left).
    pub heading_rad: f32,
    /// The settled pose seen from the moved and turned figure: the pose to start the get-up
    /// from.
    pub pose: StandardPose,
}

impl RagdollRecovery {
    /// The recovery of a body resting in `settled` (a ragdoll's
    /// [`to_standard_pose`](crate::RagdollSolver::to_standard_pose)), with `catalog`'s
    /// get-ups.
    pub fn plan(settled: &StandardPose, catalog: &CombatCatalog) -> Self {
        let turns = BodyProportions::world_turns(settled);
        let chest = turns[StandardBone::Chest.index()];
        let face_up = chest.rotate(Vec3::new(0.0, 0.0, 1.0)).y > 0.0;
        let get_up = if face_up {
            CombatMove::GetUpFromBack
        } else {
            CombatMove::GetUpFromFront
        };
        // The figure's front runs along the trunk: toward the head of a body lying face down,
        // toward the feet of one lying face up. A trunk that stands upright keeps the heading.
        let trunk = chest.rotate(Vec3::UP);
        let along = Vec3::new(trunk.x, 0.0, trunk.z);
        let heading_rad = if along.length() > 0.2 {
            let front = if face_up { along * -1.0 } else { along };
            front.x.atan2(front.z)
        } else {
            0.0
        };
        let turn = Quat::from_axis_angle(Vec3::UP, heading_rad);
        let lying = catalog.action(get_up).clip.sample(0.0, false);
        let hips = HIPS_REST + settled.hips_travel();
        let lying_hips = turn.rotate(HIPS_REST + lying.hips_travel());
        let origin = Vec3::new(hips.x - lying_hips.x, 0.0, hips.z - lying_hips.z);
        let back = turn.inverse();
        let mut pose = settled.clone();
        pose.set_rotation(
            StandardBone::Hips,
            (back * settled.rotation(StandardBone::Hips)).normalized(),
        );
        pose.set_hips_travel(back.rotate(hips - origin) - HIPS_REST);
        Self {
            get_up,
            origin,
            heading_rad,
            pose,
        }
    }
}

/// Where the hips' joint rests in the figure's frame, in hip heights.
const HIPS_REST: Vec3 = Vec3::UP;
