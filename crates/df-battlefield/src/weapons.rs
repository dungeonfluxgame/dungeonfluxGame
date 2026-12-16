//! The battle's rigid 3D weapon library, closed SRD 5.2.1 weapon catalog, dynamic stance/socket
//! placement solver, and live world-space VFX anchors
//! (`planning/battle-weapon-rigging-architecture.md`, Sections 2, 5, and 6).
//!
//! Pure Rust and target-independent (native + `wasm32-unknown-unknown`): no GPU calls and no I/O.
//! Every weapon, shield, and spellcasting focus is resolved exclusively by closed canonical
//! `snake_case` SRD 5.2.1 IDs against [`SRD_WEAPON_SPECS`] and [`WeaponManifest`] — never by
//! substring or keyword matching.

mod anchors;
mod catalog;
mod clearance;
mod grip;
mod loadout;
mod manifest;
mod stow;

pub use anchors::{
    BladeSwingSample, BowstringDraw, MAX_TRAIL_SAMPLES, WeaponAnchors, WeaponTrail,
    WeaponTrailSample,
};
pub(crate) use catalog::grip_class;
pub use catalog::{
    SRD_WEAPON_SPECS, STARTER_MESH_COUNT, STARTER_MESH_IDS, SrdWeaponSpec, build_loadout_from_ids,
    canonical_weapon_id, is_blade_class, sanitize_loadout, srd_weapon_spec,
};
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use clearance::haft_edge;
pub use clearance::{
    BodyCapsule, GUARD_REACH_M, WEAPON_HALF_THICKNESS_M, WielderBody, body_capsules, clear_of_body,
    drawn_tip, offhand_target_in_front, settle_in_hand, stands_on_guard, swing_clear,
    weapon_body_gap, weapon_ends, weapon_matrix, within_reach,
};
pub use grip::{
    GRIP_DIRECTIONS, GuardMotion, PULL_STEPS, TWO_HAND_SLACK_M, hands_share_grip, offhand_grip,
    two_hand_hold, weapon_hand_pull,
};
pub use loadout::{
    LoadoutContext, LoadoutStance, WeaponPlacement, WeaponSlotKind, WeaponUseMode, at_rest,
    resolve_loadout_placements,
};
pub use manifest::{
    ResolvedWeapon, STAFF_MOST_HEIGHTS, WeaponAliasEntry, WeaponManifest, WeaponManifestError,
    WeaponMeshEntry, is_safe_weapon_path,
};
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use stow::sling_normal;
pub use stow::{
    CROSSED_STOW_CLEARANCE_M, STOW_ABOVE_CROWN_M, STOW_ABOVE_FLOOR_M, STOW_BOW_LEAN_DEG, SlingRoom,
    back_stow_frame, body_clear_frame, held_weapon_frame, posed_crown_y,
};
