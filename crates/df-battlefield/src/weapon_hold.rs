//! The weapons in the hands of a figure its motion machine poses
//! (`planning/battle-models.md`, "The motion engine"; `df_rig::hold`,
//! `planning/battle-weapon-rigging-architecture.md` section 8). The database's moves were built
//! and checked with the rig library's hold, so such a figure is posed with it and with nothing
//! else: machine pose, feet, then here the grip in the measured hand, the weapon pointed as a
//! held weapon is ([`df_rig::WeaponHold::aim`]), the off hand kept on a two-handed weapon's
//! second grip ([`df_rig::steady_off_hand`]) and a shield faced out on its forearm
//! ([`df_rig::ShieldStrap::face_out`]), then the skin. Each weapon is drawn at the frame its
//! hold returns. A figure the manifest's clips pose keeps the page's older arm corrections and
//! socket placement instead; [`crate::animator::Animator::arms_by_hold`] says which.
use df_rig::{ArmSide, StandardBone};

mod bow;
#[cfg(any(target_arch = "wasm32", test))]
mod contact;
#[cfg(any(target_arch = "wasm32", test))]
mod haft;
mod hands;
mod holds;

pub use bow::{HeldString, held_bow_string};
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use bow::{bow_curve, curve_nocks};
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use contact::{guide_short_arm, preview_carry, single_cut};
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use haft::{HAFT_RECOVERY_S, HaftBounds};
pub use hands::{ClosedSkin, FigureHands, HandClosing, closed_skin, finger_closing};
pub use holds::{FigureHolds, HeldPose, HoldRequest, PosedRig};

fn other(side: ArmSide) -> ArmSide {
    match side {
        ArmSide::Right => ArmSide::Left,
        ArmSide::Left => ArmSide::Right,
    }
}

fn hand_bone(side: ArmSide) -> StandardBone {
    match side {
        ArmSide::Right => StandardBone::RightHand,
        ArmSide::Left => StandardBone::LeftHand,
    }
}

fn forearm_bone(side: ArmSide) -> StandardBone {
    match side {
        ArmSide::Right => StandardBone::RightLowerArm,
        ArmSide::Left => StandardBone::LeftLowerArm,
    }
}
