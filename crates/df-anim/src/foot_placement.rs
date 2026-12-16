//! Terrain-aware foot placement for standing and moving figures: each frame
//! [`FootPlacementEngine::solve`] probes the ground under both feet, locks a planted foot's
//! contact (no skating; a lock the animation has left too far behind is let go by a quick
//! step to where the animation now stands, one foot at a time, never a jump), lifts a
//! swinging foot over `max(start, landing) + clearance` so it
//! clears risers and ledges, picks each foothold so the whole sole lands on one level of the
//! ground (never across a stair's edge), lowers the pelvis on a critically damped spring so no
//! planted leg over-reaches, solves each leg with df-rig's analytic leg IK (knee pole the hips'
//! posed front, so knees always bend forward), tilts each ankle to the ground's normal within
//! anatomical bounds (pitch 30 degrees, roll 18), and balances the upper body: it leans the
//! trunk into a climb (and back a little going down) so the body's centre of mass, from
//! standard segment masses, moves over the uphill foot that carries it.
mod balance;
mod engine;
mod geometry;
mod phases;
mod plan;
mod types;

pub use engine::FootPlacementEngine;
pub use geometry::sole_heights;
#[cfg(test)]
pub(crate) use geometry::{knee_pole, slewed};
pub(crate) use phases::ankle_holds_of_poses;
pub use phases::{FootPhase, FootPhases, foot_phases_of_poses};
pub use types::{
    FEET_HANDOVER_S, FootPlacementConfig, FootPlacementFrame, FootPlacementReport, FootReport,
};
