//! The camera follow's arithmetic, kept free of the page so it is tested natively: a critically
//! damped spring that glides the camera to its goal without overshoot, and the framing of a few
//! points (the active combatant with its target or destination) at the camera's field of view,
//! and how a two-shot (`feel::Shot`) leans the camera.

#[cfg(any(target_arch = "wasm32", test))]
mod adjust;
mod arrival;
mod compose;
mod exchange;
mod fall;
mod pose;
mod reinforcements;
mod room;
mod shots;
mod spring;
mod take;
mod visibility;

pub use arrival::{ARRIVAL_FOV, Arrival, arrival_lift, arrive};
pub use compose::{compose, compose_take};
pub use exchange::Exchange;
pub use fall::fall_insert;
#[cfg(any(target_arch = "wasm32", test))]
pub use fall::paired_fall;
pub use pose::{Figure, Pose, Subject};
pub use reinforcements::reinforcements;
pub use room::{Frame, Panel, Room, Scenery};
pub use shots::{Overview, fallen, overview, portrait, reaction};
pub use spring::{
    Framing, Spring, TWO_SHOT_LOWEST_PITCH, fit_distance, framing, lean_into, wrapped,
};
pub use take::{Coverage, Receiver, Take};
pub use visibility::{
    AREA_PITCH, FIGURE_SHARE, FIGURE_SHARE_BAND, FOLLOW_PITCH, HIGHEST_PITCH, LEAST_FIGURE_SHARE,
    MOST_HIDDEN_SHARE, NEAR_FIELD_M, NEAREST_FIGURE_M, OVERVIEW_PITCH, VICTORY_HIGHEST_PITCH,
    VICTORY_PITCH, YAW_KEPT, blocks_subject, crosses_action, figure_share, hidden_share,
    in_the_way, nearest_m,
};

pub(crate) use room::CLEARED_SHARE;
pub(crate) use spring::dot;
pub(crate) use visibility::{
    fit_points, hidden_points, overlap_tenths, placed, raised, screen_box, sized,
};
