//! Pure-Rust auto-grip weapon normalization (`planning/battle-weapon-rigging-architecture.md`,
//! Sections 2 & 3). Aligns arbitrary static weapon, shield, or focus GLBs to a single canonical
//! coordinate contract (grip at `(0, 0, 0)`, `+Y` shaft/blade, `+Z` cutting edge/front, real-world
//! SRD metres) using triangle-area-weighted 3x3 cyclic Jacobi PCA, deterministic 64-slice sign
//! disambiguation, an archetype-banded handle finder, and 4-byte-aligned GLB baking.
//!
//! The grip is found on the weapon's thickness profile (the cross-section's exact extent across
//! `X` and the other cross axis in each slice): a hand closes on a handle-like hand-wide stretch
//! of the class's grip band, as thin and as near where the class holds a weapon as the mesh
//! allows, clear of the head or guard, and [`WeaponMeta`] says how thick the handle is there. It
//! only measures; fitting a handle to a hand is the drawing side's.
mod handle;
mod pack;
mod pca;
mod profile;
mod types;

pub use pack::pack_rigid_mesh_glb;
pub use types::{HandleFit, WEAPON_CLASS_COUNT, WeaponClass, WeaponMeta};

use self::handle::{Handle, build_weapon_meta, find_grip_origin};
use self::pca::{area_weighted_pca, assign_provisional_axes, rotate_positions};
use self::profile::{build_slice_profile, needs_front_flip, needs_primary_flip, primary_coord};
use crate::error::{RigError, WeaponCause};
use crate::math::{Quat, Vec3};
use crate::rig::RigidMesh;

/// Allowed range for `target_length_m` (metres).
const MINIMUM_TARGET_LENGTH_M: f32 = 0.05;
const MAXIMUM_TARGET_LENGTH_M: f32 = 20.0;

/// Normalizes an arbitrary static weapon, shield, or focus GLB into canonical grip-origin metres,
/// baking the alignment, origin translation, and scale into a 4-byte-aligned GLB alongside its
/// [`WeaponMeta`].
pub fn normalize_weapon_glb(
    bytes: &[u8],
    class: WeaponClass,
    target_length_m: f32,
) -> Result<(Vec<u8>, WeaponMeta), RigError> {
    if !target_length_m.is_finite()
        || !(MINIMUM_TARGET_LENGTH_M..=MAXIMUM_TARGET_LENGTH_M).contains(&target_length_m)
    {
        return Err(RigError::InvalidWeapon {
            cause: WeaponCause::InvalidTargetLength,
        });
    }
    let mut mesh = RigidMesh::from_glb(bytes)?;
    if mesh.positions.is_empty() || mesh.indices.len() < 3 {
        return Err(RigError::InvalidWeapon {
            cause: WeaponCause::EmptyMesh,
        });
    }

    let pca = area_weighted_pca(&mesh.positions, &mesh.indices)?;
    let (e_x, e_y, e_z) = assign_provisional_axes(class, &pca);
    // Rotation mapping input world coordinates into provisional weapon space:
    // input vector e_x -> +X, e_y -> +Y, e_z -> +Z.
    let mut rotation = Quat::from_basis(e_x, e_y, e_z).inverse().normalized();

    let mut provisional = rotate_positions(&mesh.positions, rotation);
    let mut profile = build_slice_profile(&provisional, &mesh.indices, class)?;

    if needs_primary_flip(class, &profile, rotation) {
        let flip = match class {
            WeaponClass::Crossbow => Quat::from_axis_angle(Vec3::UP, std::f32::consts::PI),
            _ => Quat::from_axis_angle(Vec3::new(1.0, 0.0, 0.0), std::f32::consts::PI),
        };
        rotation = (flip * rotation).normalized();
        provisional = rotate_positions(&mesh.positions, rotation);
        profile = build_slice_profile(&provisional, &mesh.indices, class)?;
    }

    if class == WeaponClass::Crossbow && rotation.rotate(Vec3::UP).y < 0.0 {
        let roll = Quat::from_axis_angle(Vec3::new(0.0, 0.0, 1.0), std::f32::consts::PI);
        rotation = (roll * rotation).normalized();
        provisional = rotate_positions(&mesh.positions, rotation);
        profile = build_slice_profile(&provisional, &mesh.indices, class)?;
    }

    if needs_front_flip(class, &profile, &provisional, rotation) {
        let flip = Quat::from_axis_angle(Vec3::UP, std::f32::consts::PI);
        rotation = (flip * rotation).normalized();
        provisional = rotate_positions(&mesh.positions, rotation);
        profile = build_slice_profile(&provisional, &mesh.indices, class)?;
    }

    let raw_length = profile.primary_max - profile.primary_min;
    if !raw_length.is_finite() || raw_length <= 1e-6 {
        return Err(RigError::InvalidWeapon {
            cause: WeaponCause::DegenerateExtent,
        });
    }
    let scale = target_length_m / raw_length;
    let grip_provisional = find_grip_origin(class, &profile, &provisional, target_length_m);

    for (slot, point) in mesh.positions.iter_mut().zip(provisional.iter()) {
        let baked = (*point - grip_provisional) * scale;
        *slot = baked.to_array();
    }
    for normal in &mut mesh.normals {
        let rotated = rotation.rotate(Vec3::from_array(*normal));
        *normal = rotated.normalized().unwrap_or(Vec3::UP).to_array();
    }
    for tangent in &mut mesh.tangents {
        let axis = Vec3::new(tangent[0], tangent[1], tangent[2]);
        if axis.length() > 1e-6 {
            let rotated = rotation.rotate(axis).normalized().unwrap_or(Vec3::ZERO);
            *tangent = [rotated.x, rotated.y, rotated.z, tangent[3]];
        }
    }

    let baked_vecs: Vec<Vec3> = mesh
        .positions
        .iter()
        .copied()
        .map(Vec3::from_array)
        .collect();
    let baked_profile = build_slice_profile(&baked_vecs, &mesh.indices, class)?;
    let meta = build_weapon_meta(class, target_length_m, &baked_vecs, &baked_profile);
    let packed = pack_rigid_mesh_glb(&mesh)?;
    Ok((packed, meta))
}

/// Finds the grip again on a weapon GLB that already obeys the canonical axes and is in metres
/// (a [`normalize_weapon_glb`] result turned by hand, or a baked weapon whose raw source is
/// gone): moves the primary grip onto the handle at the origin and measures its [`WeaponMeta`]
/// anew. Its length along the long axis is kept as it is.
pub fn regrip_weapon_glb(
    bytes: &[u8],
    class: WeaponClass,
) -> Result<(Vec<u8>, WeaponMeta), RigError> {
    let mut mesh = RigidMesh::from_glb(bytes)?;
    if mesh.positions.is_empty() || mesh.indices.len() < 3 {
        return Err(RigError::InvalidWeapon {
            cause: WeaponCause::EmptyMesh,
        });
    }
    let points: Vec<Vec3> = mesh
        .positions
        .iter()
        .copied()
        .map(Vec3::from_array)
        .collect();
    let profile = build_slice_profile(&points, &mesh.indices, class)?;
    let length_m = profile.extent();
    let grip = find_grip_origin(class, &profile, &points, length_m);
    let baked: Vec<Vec3> = points.iter().map(|point| *point - grip).collect();
    for (slot, point) in mesh.positions.iter_mut().zip(baked.iter()) {
        *slot = point.to_array();
    }
    let baked_profile = build_slice_profile(&baked, &mesh.indices, class)?;
    let meta = build_weapon_meta(class, length_m, &baked, &baked_profile);
    let packed = pack_rigid_mesh_glb(&mesh)?;
    Ok((packed, meta))
}

/// Measures the handle of a baked weapon GLB (canonical axes, metres) at the grips `meta` gives
/// it, without moving anything: whether each hand closes on a handle-like stretch and the
/// handle sizes there. A decimated or hand-edited mesh is checked against its manifest with it.
pub fn measure_weapon_handle(bytes: &[u8], meta: &WeaponMeta) -> Result<HandleFit, RigError> {
    let mesh = RigidMesh::from_glb(bytes)?;
    if mesh.positions.is_empty() || mesh.indices.len() < 3 {
        return Err(RigError::InvalidWeapon {
            cause: WeaponCause::EmptyMesh,
        });
    }
    let points: Vec<Vec3> = mesh
        .positions
        .iter()
        .copied()
        .map(Vec3::from_array)
        .collect();
    let class = meta.class;
    let profile = build_slice_profile(&points, &mesh.indices, class)?;
    let Some(handle) = Handle::new(class, &profile, profile.extent()) else {
        return Ok(HandleFit {
            primary_on_handle: false,
            secondary_on_handle: None,
            primary_handle_half_m: None,
            secondary_handle_half_m: None,
            handle_run_m: None,
        });
    };
    let primary = profile.bin_at(primary_coord(Vec3::from_array(meta.primary_grip_m), class));
    let secondary = meta
        .secondary_grip_m
        .map(|offset_m| profile.bin_at(profile.slice_primary(primary) + offset_m));
    Ok(HandleFit {
        primary_on_handle: handle.is_on_handle(primary),
        secondary_on_handle: secondary.map(|bin| handle.is_on_handle(bin)),
        primary_handle_half_m: handle.handle_half_m(primary, 1.0),
        secondary_handle_half_m: secondary.and_then(|bin| handle.handle_half_m(bin, 1.0)),
        handle_run_m: handle.run(primary),
    })
}
