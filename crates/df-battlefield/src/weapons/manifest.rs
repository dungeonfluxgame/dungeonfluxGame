//! Weapon mesh manifest schema, validation, alias resolution, and wielder scale helpers.

use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};

use serde::{Deserialize, Serialize};

#[cfg(any(target_arch = "wasm32", test))]
use df_rig::WeaponSocket;
use df_rig::{WeaponClass, WeaponMeta};

#[cfg(any(target_arch = "wasm32", test))]
use crate::models::{AnimProfile, AnimState};

use super::catalog::{SRD_WEAPON_SPECS, canonical_weapon_id};
#[cfg(any(target_arch = "wasm32", test))]
use super::catalog::{build_loadout_from_ids, srd_weapon_spec};
#[cfg(any(target_arch = "wasm32", test))]
use super::loadout::{LoadoutContext, LoadoutStance, WeaponUseMode, resolve_loadout_placements};

/// Maximum allowed weapon length in metres when validating manifest entries.
const MAXIMUM_WEAPON_LENGTH_M: f32 = 20.0;
/// Minimum allowed weapon length in metres when validating manifest entries.
const MINIMUM_WEAPON_LENGTH_M: f32 = 0.05;
/// The tallest a staff is drawn, in its wielder's heights (a Small wielder's size-band weapon
/// scale would otherwise stand it over their head).
pub const STAFF_MOST_HEIGHTS: f32 = 1.1;

/// One normalized weapon `.glb` mesh entry inside `assets/battle/weapons/manifest.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeaponMeshEntry {
    /// Relative low-poly LOD `.glb` file path inside `assets/battle/weapons/` (e.g.
    /// `"longsword.glb"`).
    pub file: String,
    /// Optional relative high-poly hero `.glb` file path inside `assets/battle/weapons/`
    /// (e.g. `"high/longsword.glb"`) used by close-up showcase & Character Creator modes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high_poly_file: Option<String>,
    /// Baked grip, tip, blade-base, and bowstring metadata produced by
    /// `df_rig::normalize_weapon_glb`.
    pub meta: WeaponMeta,
    /// Cross-section scale `[across X, across Z]` (across `Y` for a crossbow, whose long axis
    /// is `Z`), for an image-to-3D mesh modelled thicker than the weapon it draws; `[1, 1]`
    /// when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub girth: Option<[f32; 2]>,
}

/// Maps one canonical SRD 5.2.1 weapon, shield, or focus ID onto a starter mesh entry in
/// [`WeaponManifest`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeaponAliasEntry {
    /// Key in [`WeaponManifest::meshes`].
    pub mesh: String,
    pub class: WeaponClass,
    /// Target SRD real-world length in metres (scales shared starter silhouettes accurately).
    pub length_m: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grip_cant_deg: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_grip_m: Option<f32>,
}

/// Manifest at `assets/battle/weapons/manifest.json` (`wire::WEAPON_MANIFEST_FILE`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeaponManifest {
    pub meshes: BTreeMap<String, WeaponMeshEntry>,
    #[serde(default)]
    pub aliases: BTreeMap<String, WeaponAliasEntry>,
}

/// Why a [`WeaponManifest`] is invalid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeaponManifestError {
    EmptyMeshes,
    InvalidPath { mesh: String, file: String },
    InvalidLength { entry: String },
    MissingAliasMesh { alias: String, mesh: String },
}

impl Display for WeaponManifestError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyMeshes => formatter.write_str("weapon manifest lists no starter meshes"),
            Self::InvalidPath { mesh, file } => {
                write!(formatter, "weapon mesh {mesh} has unsafe file path {file}")
            }
            Self::InvalidLength { entry } => {
                write!(formatter, "weapon entry {entry} has out-of-range length")
            }
            Self::MissingAliasMesh { alias, mesh } => {
                write!(formatter, "weapon alias {alias} names unknown mesh {mesh}")
            }
        }
    }
}

impl std::error::Error for WeaponManifestError {}

/// Resolved mesh file, scaling factor, and effective [`WeaponMeta`] for one canonical weapon ID.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedWeapon<'a> {
    pub mesh_id: &'a str,
    pub file: &'a str,
    /// Uniform multiplier converting the starter mesh's baked length into this weapon's SRD length.
    pub length_scale: f32,
    /// The mesh's cross-section scale ([`WeaponMeshEntry::girth`]).
    pub girth: [f32; 2],
    pub meta: WeaponMeta,
}

impl ResolvedWeapon<'_> {
    /// Resolve a single equipped item exactly as the battle would with
    /// the other slots empty. The mesh alone cannot distinguish a book
    /// from a shield or say when a free hand takes a second grip.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn preview_grip(&self) -> (WeaponSocket, WeaponUseMode) {
        let id = self.meta.id.as_str();
        if let Some(spec) = srd_weapon_spec(id)
            && let Some(loadout) =
                build_loadout_from_ids(&[id], spec.is_shield, spec.is_focus.then_some(id))
        {
            let profile = AnimProfile::default();
            let context = LoadoutContext {
                stance: LoadoutStance::initial_for(&profile, &loadout),
                anim_state: AnimState::Idle,
                active_attack_id: None,
                thrown_released: false,
                profile: &profile,
            };
            if let Some(item) = resolve_loadout_placements(&loadout, &context)
                .into_iter()
                .find(|item| item.is_primary_active)
            {
                return (item.socket, item.mode);
            }
        }
        (self.meta.default_active_socket, WeaponUseMode::OneHanded)
    }

    /// The scale this weapon is drawn at in the hands of a wielder `height_m` metres tall: the
    /// wielder's weapon scale ([`df_rig::wielder_weapon_scale`]) times [`Self::length_scale`],
    /// a staff no taller than [`STAFF_MOST_HEIGHTS`] of them.
    #[must_use]
    pub fn drawn_scale(&self, height_m: f32) -> f32 {
        let scale = df_rig::wielder_weapon_scale(height_m) * self.length_scale;
        if self.meta.class == WeaponClass::Staff && self.meta.length_m > 0.0 {
            scale.min(STAFF_MOST_HEIGHTS * height_m / self.meta.length_m)
        } else {
            scale
        }
    }
}

/// Whether `path` is a safe relative `.glb` path inside `assets/battle/weapons/`.
#[must_use]
pub fn is_safe_weapon_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.starts_with('.')
        && !path.contains("..")
        && !path.contains('\\')
        && path.ends_with(".glb")
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'/'))
}

impl WeaponManifest {
    /// Validates every mesh path, length bound, and alias target.
    pub fn validate(&self) -> Result<(), WeaponManifestError> {
        if self.meshes.is_empty() {
            return Err(WeaponManifestError::EmptyMeshes);
        }
        for (mesh_id, entry) in &self.meshes {
            if !is_safe_weapon_path(&entry.file) {
                return Err(WeaponManifestError::InvalidPath {
                    mesh: mesh_id.clone(),
                    file: entry.file.clone(),
                });
            }
            if let Some(high) = &entry.high_poly_file
                && !is_safe_weapon_path(high)
            {
                return Err(WeaponManifestError::InvalidPath {
                    mesh: mesh_id.clone(),
                    file: high.clone(),
                });
            }
            if !entry.meta.length_m.is_finite()
                || !(MINIMUM_WEAPON_LENGTH_M..=MAXIMUM_WEAPON_LENGTH_M)
                    .contains(&entry.meta.length_m)
            {
                return Err(WeaponManifestError::InvalidLength {
                    entry: mesh_id.clone(),
                });
            }
        }
        for (alias_id, alias) in &self.aliases {
            if !self.meshes.contains_key(&alias.mesh) {
                return Err(WeaponManifestError::MissingAliasMesh {
                    alias: alias_id.clone(),
                    mesh: alias.mesh.clone(),
                });
            }
            if !alias.length_m.is_finite()
                || !(MINIMUM_WEAPON_LENGTH_M..=MAXIMUM_WEAPON_LENGTH_M).contains(&alias.length_m)
            {
                return Err(WeaponManifestError::InvalidLength {
                    entry: alias_id.clone(),
                });
            }
        }
        Ok(())
    }

    /// Every allowlisted `.glb` file path named by this manifest (both low-poly and optional
    /// high-poly).
    #[must_use]
    pub fn files(&self) -> Vec<&str> {
        self.meshes
            .values()
            .flat_map(|entry| {
                std::iter::once(entry.file.as_str()).chain(entry.high_poly_file.as_deref())
            })
            .collect()
    }

    /// Resolves a canonical SRD weapon, shield, or focus ID to its starter mesh entry and scaled
    /// metadata.
    #[must_use]
    pub fn resolve(&self, weapon_id: &str) -> Option<ResolvedWeapon<'_>> {
        let canonical = canonical_weapon_id(weapon_id).unwrap_or(weapon_id);
        if let Some(alias) = self.aliases.get(canonical) {
            let (mesh_id, mesh_entry) = self.meshes.get_key_value(&alias.mesh)?;
            let length_scale = (alias.length_m
                / mesh_entry.meta.length_m.max(MINIMUM_WEAPON_LENGTH_M))
            .clamp(0.25, 4.0);
            let mut meta = mesh_entry.meta.clone();
            meta.id = canonical.to_owned();
            meta.class = alias.class;
            meta.length_m = alias.length_m;
            if let Some(cant) = alias.grip_cant_deg {
                meta.grip_cant_deg = cant;
            }
            if let Some(secondary) = alias.secondary_grip_m {
                meta.secondary_grip_m = Some(secondary);
            }
            meta.clamp_offhand_ik = alias.class.clamp_offhand_ik();
            meta.default_active_socket = alias.class.default_active_socket();
            meta.default_stow_socket = alias.class.default_stow_socket();
            return Some(ResolvedWeapon {
                mesh_id: mesh_id.as_str(),
                file: mesh_entry.file.as_str(),
                length_scale,
                girth: mesh_entry.girth.unwrap_or([1.0, 1.0]),
                meta,
            });
        }
        let (mesh_id, mesh_entry) = self.meshes.get_key_value(canonical)?;
        Some(ResolvedWeapon {
            mesh_id: mesh_id.as_str(),
            file: mesh_entry.file.as_str(),
            length_scale: 1.0,
            girth: mesh_entry.girth.unwrap_or([1.0, 1.0]),
            meta: mesh_entry.meta.clone(),
        })
    }

    /// Builds a complete alias table covering every entry in [`SRD_WEAPON_SPECS`] whose starter
    /// mesh exists in `meshes`.
    #[must_use]
    pub fn aliases_for_meshes(
        meshes: &BTreeMap<String, WeaponMeshEntry>,
    ) -> BTreeMap<String, WeaponAliasEntry> {
        let mut aliases = BTreeMap::new();
        for spec in SRD_WEAPON_SPECS {
            let mesh = if meshes.contains_key(spec.id) {
                spec.id
            } else if meshes.contains_key(spec.starter_mesh) {
                spec.starter_mesh
            } else {
                continue;
            };
            aliases.insert(
                spec.id.to_owned(),
                WeaponAliasEntry {
                    mesh: mesh.to_owned(),
                    class: spec.class,
                    length_m: spec.length_m,
                    grip_cant_deg: Some(spec.class.grip_cant_deg()),
                    secondary_grip_m: spec.class.default_secondary_grip_m(),
                },
            );
        }
        aliases
    }
}
