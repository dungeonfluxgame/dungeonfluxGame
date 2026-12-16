//! The effects playing now: each cue the host sends becomes timed parts (a missile's flight, a
//! held beam, an impact, a burst over an area, a glow, a mark), laid out from where its creatures
//! stood and timed to read at a person's pace: a launch after the attacker's wind-up, a flight
//! of at least its form's least travel, an impact as long as its form says, and the attacks of one
//! actor in one read launched one after another. A hit lands in its target and flashes it; a miss
//! flies past and strikes the floor beyond. Each part's start and end are logged for the host's
//! `BATTLE vfx` lines. Kept free of the GPU, so the timing and pieces are tested natively.

mod blade_trail;
mod draw;
mod layout;
mod melee;
mod player;
mod sorcery;
mod types;

pub use draw::ShotPreview;
pub use player::VfxPlay;
pub use types::{
    Aim, BLOW_AT_MS, FLASH_MS, Landing, LandingKind, Place, STAGGER_MS, Staged, StagedArea,
    VfxFrame,
};

pub(crate) use types::{
    AREA_FLASH_AFTER_MS, FEET_PER_SQUARE, FLOOR_LIFT_M, Piece, chest, cross, hand, seed_of,
    smoothstep, unit,
};
