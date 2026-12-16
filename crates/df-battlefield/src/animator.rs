//! How a rigged figure moves, kept free of the page so it is tested natively
//! (planning/battle-models.md, "Drawing and driving"). The feed says what each figure does
//! ([`feed_acts`]); an [`Animator`] per figure turns that, its pose and its walk into a
//! standard-skeleton pose each frame: a base state (idle breathing, a walk or run whose clip
//! speed matches the figure's pace, lying when prone, down or dead) with actions played over it
//! (a cast, a strike), each switch inertialized over [`CROSSFADE_MS`] by `df_rig`'s motion port
//! (the outgoing pose's offset and velocity decay into the new motion, so a figure interrupted
//! mid-swing keeps its momentum), and a flinch laid on top when the hit flash shows. What each
//! state plays comes from the models manifest's table, fallbacks
//! included. Every change of state is a log line ([`change_entry`]).
//!
//! A figure given a motion machine ([`Animator::attach_engine`]) stands, walks and runs by it
//! and plays the moves the battle scripts cue ([`Animator::cue`], `crate::motion_driver`); the
//! manifest's table still keeps the figure's state and the time of each act, and plays any act
//! no cue replaced. A figure with no machine plays the table as before.

mod blend;
#[cfg(any(target_arch = "wasm32", test))]
mod contact;
mod feed;
mod grounding;
mod guard;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod injury;
mod math;
mod procedural;
#[cfg(any(target_arch = "wasm32", test))]
#[path = "sole_contact.rs"]
pub(crate) mod sole_contact;
mod state;

// Re-imported for sibling submodules `injury` and `sole_contact` via `super::`.
#[cfg(any(target_arch = "wasm32", test))]
use df_rig::{IkPose, IkSolver, LegIkConfig, LegSide, Quat, StandardBone, Vec3};
#[cfg(any(target_arch = "wasm32", test))]
use math::{X, Z, about, ease};

pub use blend::{CROSSFADE_MS, GET_UP_MS};
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use contact::{Crossing, Punch, contact_share};
pub use feed::{
    ATTACK_EVENT, DAMAGE_EVENT, FeedAct, Pace, Role, SPELL_EVENT, StateChange, TURN_EVENT,
    action_ms, action_ms_for, aim_turn, aim_turn_for, change_entry, dodge_start_ms, failure_entry,
    feed_acts, load_entry, move_pace, move_pace_for, moving_state, pace, release_ms,
    release_ms_for, release_pose, release_pose_for,
};
#[cfg(test)]
pub(crate) use grounding::SupportPoint;
pub use grounding::{
    BodyAnchors, Footing, ReleaseHand, body_anchors, figure_matrix, footing, ground_lift,
    hip_height_m, plant_standing_feet, release_hand,
};
pub use math::{idle_phase_ms, turn_toward};
pub use procedural::{FLINCH_MS, LIE_MS, STRIKE_MS, duck, stand};
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use procedural::{balance_stride, balance_strike, carry_cut, on_square};
#[cfg(test)]
pub(crate) use procedural::{brace_for_hit, settle_hit};
pub use state::{Animator, FigureInput, HURT_WAIT_MS, TURN_RADIANS_PER_S};
