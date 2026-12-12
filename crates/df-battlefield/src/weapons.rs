//! The battle's rigid 3D weapon library, closed SRD 5.2.1 weapon catalog, dynamic stance/socket
//! placement solver, and live world-space VFX anchors
//! (`planning/battle-weapon-rigging-architecture.md`, Sections 2, 5, and 6).
//!
//! Pure Rust and target-independent (native + `wasm32-unknown-unknown`): no GPU calls and no I/O.
//! Every weapon, shield, and spellcasting focus is resolved exclusively by closed canonical
//! `snake_case` SRD 5.2.1 IDs against [`SRD_WEAPON_SPECS`] and [`WeaponManifest`] — never by
//! substring or keyword matching.

use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};

use serde::{Deserialize, Serialize};

use df_rig::{WeaponClass, WeaponMeta, WeaponSocket};

use crate::models::{AnimProfile, AnimState, AnimStyle};
use crate::wire::{CueKind, CueView, WeaponLoadout};

/// Number of canonical starter `.glb` meshes covering all 38 SRD 5.2.1 weapons, shield, and foci.
pub const STARTER_MESH_COUNT: usize = 20;
/// Maximum samples kept in a combatant's live weapon-swing VFX trail ring buffer (~160 ms @ 60fps).
pub const MAX_TRAIL_SAMPLES: usize = 10;
/// Maximum allowed weapon length in metres when validating manifest entries.
const MAXIMUM_WEAPON_LENGTH_M: f32 = 20.0;
/// Minimum allowed weapon length in metres when validating manifest entries.
const MINIMUM_WEAPON_LENGTH_M: f32 = 0.05;

/// Canonical starter mesh IDs generated for `assets/battle/weapons/`.
pub const STARTER_MESH_IDS: [&str; STARTER_MESH_COUNT] = [
    "longsword",
    "shortsword",
    "greatsword",
    "rapier",
    "scimitar",
    "dagger",
    "battleaxe",
    "handaxe",
    "greataxe",
    "mace",
    "warhammer",
    "maul",
    "spear",
    "halberd",
    "quarterstaff",
    "longbow",
    "light_crossbow",
    "shield",
    "wand",
    "spellbook",
];

/// Closed SRD 5.2.1 specification for one weapon, shield, or spellcasting focus
/// (SRD 5.2.1 pp. 89-96, verified 1:1 against `assets/battle/data/weapons.lua`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SrdWeaponSpec {
    pub id: &'static str,
    pub starter_mesh: &'static str,
    pub class: WeaponClass,
    pub length_m: f32,
    pub is_versatile: bool,
    pub is_light: bool,
    pub is_ranged: bool,
    pub is_thrown: bool,
    pub is_two_handed: bool,
    pub is_focus: bool,
    pub is_shield: bool,
    pub offhand_focus: bool,
}

#[derive(Clone, Copy)]
struct MeleeFlags {
    versatile: bool,
    light: bool,
    thrown: bool,
    two_handed: bool,
}

impl MeleeFlags {
    const PLAIN: Self = Self {
        versatile: false,
        light: false,
        thrown: false,
        two_handed: false,
    };
    const LIGHT: Self = Self {
        light: true,
        ..Self::PLAIN
    };
    const LIGHT_THROWN: Self = Self {
        light: true,
        thrown: true,
        ..Self::PLAIN
    };
    const THROWN: Self = Self {
        thrown: true,
        ..Self::PLAIN
    };
    const VERSATILE: Self = Self {
        versatile: true,
        ..Self::PLAIN
    };
    const VERSATILE_THROWN: Self = Self {
        versatile: true,
        thrown: true,
        ..Self::PLAIN
    };
    const TWO_HANDED: Self = Self {
        two_handed: true,
        ..Self::PLAIN
    };
}

impl SrdWeaponSpec {
    const fn melee(
        id: &'static str,
        starter_mesh: &'static str,
        class: WeaponClass,
        length_m: f32,
        flags: MeleeFlags,
    ) -> Self {
        Self {
            id,
            starter_mesh,
            class,
            length_m,
            is_versatile: flags.versatile,
            is_light: flags.light,
            is_ranged: false,
            is_thrown: flags.thrown,
            is_two_handed: flags.two_handed,
            is_focus: false,
            is_shield: false,
            offhand_focus: false,
        }
    }

    const fn ranged(
        id: &'static str,
        starter_mesh: &'static str,
        class: WeaponClass,
        length_m: f32,
        is_light: bool,
        is_thrown: bool,
        is_two_handed: bool,
    ) -> Self {
        Self {
            id,
            starter_mesh,
            class,
            length_m,
            is_versatile: false,
            is_light,
            is_ranged: true,
            is_thrown,
            is_two_handed,
            is_focus: false,
            is_shield: false,
            offhand_focus: false,
        }
    }

    const fn focus(
        id: &'static str,
        starter_mesh: &'static str,
        class: WeaponClass,
        length_m: f32,
        offhand_focus: bool,
    ) -> Self {
        Self {
            id,
            starter_mesh,
            class,
            length_m,
            is_versatile: false,
            is_light: false,
            is_ranged: false,
            is_thrown: false,
            is_two_handed: false,
            is_focus: true,
            is_shield: false,
            offhand_focus,
        }
    }
}

/// Exhaustive closed table of all 38 SRD 5.2.1 weapons, shield, and spellcasting foci/tomes.
pub const SRD_WEAPON_SPECS: &[SrdWeaponSpec] = &[
    // Simple melee weapons (10)
    SrdWeaponSpec::melee(
        "club",
        "mace",
        WeaponClass::OneHandedHafted,
        0.58,
        MeleeFlags::LIGHT,
    ),
    SrdWeaponSpec::melee(
        "dagger",
        "dagger",
        WeaponClass::Dagger,
        0.36,
        MeleeFlags::LIGHT_THROWN,
    ),
    SrdWeaponSpec::melee(
        "greatclub",
        "maul",
        WeaponClass::TwoHandedHafted,
        1.25,
        MeleeFlags::TWO_HANDED,
    ),
    SrdWeaponSpec::melee(
        "handaxe",
        "handaxe",
        WeaponClass::OneHandedHafted,
        0.42,
        MeleeFlags::LIGHT_THROWN,
    ),
    SrdWeaponSpec::melee(
        "javelin",
        "spear",
        WeaponClass::Thrown,
        1.50,
        MeleeFlags::THROWN,
    ),
    SrdWeaponSpec::melee(
        "light_hammer",
        "warhammer",
        WeaponClass::OneHandedHafted,
        0.38,
        MeleeFlags::LIGHT_THROWN,
    ),
    SrdWeaponSpec::melee(
        "mace",
        "mace",
        WeaponClass::OneHandedHafted,
        0.68,
        MeleeFlags::PLAIN,
    ),
    SrdWeaponSpec::melee(
        "quarterstaff",
        "quarterstaff",
        WeaponClass::Staff,
        1.75,
        MeleeFlags::VERSATILE,
    ),
    SrdWeaponSpec::melee(
        "sickle",
        "scimitar",
        WeaponClass::OneHandedBlade,
        0.44,
        MeleeFlags::LIGHT,
    ),
    SrdWeaponSpec::melee(
        "spear",
        "spear",
        WeaponClass::Polearm,
        1.90,
        MeleeFlags::VERSATILE_THROWN,
    ),
    // Simple ranged weapons (4)
    SrdWeaponSpec::ranged(
        "dart",
        "dagger",
        WeaponClass::Thrown,
        0.26,
        false,
        true,
        false,
    ),
    SrdWeaponSpec::ranged(
        "light_crossbow",
        "light_crossbow",
        WeaponClass::Crossbow,
        0.78,
        false,
        false,
        true,
    ),
    SrdWeaponSpec::ranged(
        "shortbow",
        "longbow",
        WeaponClass::Bow,
        1.20,
        false,
        false,
        true,
    ),
    SrdWeaponSpec::ranged(
        "sling",
        "wand",
        WeaponClass::Thrown,
        0.32,
        false,
        false,
        false,
    ),
    // Martial melee weapons (18)
    SrdWeaponSpec::melee(
        "battleaxe",
        "battleaxe",
        WeaponClass::OneHandedHafted,
        0.80,
        MeleeFlags::VERSATILE,
    ),
    SrdWeaponSpec::melee(
        "flail",
        "mace",
        WeaponClass::OneHandedHafted,
        0.76,
        MeleeFlags::PLAIN,
    ),
    SrdWeaponSpec::melee(
        "glaive",
        "halberd",
        WeaponClass::Polearm,
        2.15,
        MeleeFlags::TWO_HANDED,
    ),
    SrdWeaponSpec::melee(
        "greataxe",
        "greataxe",
        WeaponClass::TwoHandedHafted,
        1.38,
        MeleeFlags::TWO_HANDED,
    ),
    SrdWeaponSpec::melee(
        "greatsword",
        "greatsword",
        WeaponClass::TwoHandedBlade,
        1.42,
        MeleeFlags::TWO_HANDED,
    ),
    SrdWeaponSpec::melee(
        "halberd",
        "halberd",
        WeaponClass::Polearm,
        2.20,
        MeleeFlags::TWO_HANDED,
    ),
    SrdWeaponSpec::melee(
        "lance",
        "spear",
        WeaponClass::Polearm,
        2.45,
        MeleeFlags::TWO_HANDED,
    ),
    SrdWeaponSpec::melee(
        "longsword",
        "longsword",
        WeaponClass::OneHandedBlade,
        1.04,
        MeleeFlags::VERSATILE,
    ),
    SrdWeaponSpec::melee(
        "maul",
        "maul",
        WeaponClass::TwoHandedHafted,
        1.35,
        MeleeFlags::TWO_HANDED,
    ),
    SrdWeaponSpec::melee(
        "morningstar",
        "mace",
        WeaponClass::OneHandedHafted,
        0.78,
        MeleeFlags::PLAIN,
    ),
    SrdWeaponSpec::melee(
        "pike",
        "spear",
        WeaponClass::Polearm,
        2.50,
        MeleeFlags::TWO_HANDED,
    ),
    SrdWeaponSpec::melee(
        "rapier",
        "rapier",
        WeaponClass::OneHandedBlade,
        1.06,
        MeleeFlags::PLAIN,
    ),
    SrdWeaponSpec::melee(
        "scimitar",
        "scimitar",
        WeaponClass::OneHandedBlade,
        0.86,
        MeleeFlags::LIGHT,
    ),
    SrdWeaponSpec::melee(
        "shortsword",
        "shortsword",
        WeaponClass::OneHandedBlade,
        0.68,
        MeleeFlags::LIGHT,
    ),
    SrdWeaponSpec::melee(
        "trident",
        "spear",
        WeaponClass::Polearm,
        1.95,
        MeleeFlags::VERSATILE_THROWN,
    ),
    SrdWeaponSpec::melee(
        "warhammer",
        "warhammer",
        WeaponClass::OneHandedHafted,
        0.78,
        MeleeFlags::VERSATILE,
    ),
    SrdWeaponSpec::melee(
        "war_pick",
        "battleaxe",
        WeaponClass::OneHandedHafted,
        0.74,
        MeleeFlags::VERSATILE,
    ),
    SrdWeaponSpec::melee(
        "whip",
        "rapier",
        WeaponClass::OneHandedBlade,
        0.95,
        MeleeFlags::PLAIN,
    ),
    // Martial ranged weapons (6)
    SrdWeaponSpec::ranged(
        "blowgun",
        "wand",
        WeaponClass::Wand,
        0.70,
        false,
        false,
        false,
    ),
    SrdWeaponSpec::ranged(
        "hand_crossbow",
        "light_crossbow",
        WeaponClass::Crossbow,
        0.42,
        true,
        false,
        false,
    ),
    SrdWeaponSpec::ranged(
        "heavy_crossbow",
        "light_crossbow",
        WeaponClass::Crossbow,
        0.92,
        false,
        false,
        true,
    ),
    SrdWeaponSpec::ranged(
        "longbow",
        "longbow",
        WeaponClass::Bow,
        1.68,
        false,
        false,
        true,
    ),
    SrdWeaponSpec::ranged(
        "musket",
        "light_crossbow",
        WeaponClass::Crossbow,
        1.18,
        false,
        false,
        true,
    ),
    SrdWeaponSpec::ranged(
        "pistol",
        "light_crossbow",
        WeaponClass::Crossbow,
        0.34,
        false,
        false,
        false,
    ),
    // Shield (1)
    SrdWeaponSpec {
        id: "shield",
        starter_mesh: "shield",
        class: WeaponClass::Shield,
        length_m: 0.76,
        is_versatile: false,
        is_light: false,
        is_ranged: false,
        is_thrown: false,
        is_two_handed: false,
        is_focus: false,
        is_shield: true,
        offhand_focus: false,
    },
    // Spellcasting foci & tomes (12)
    SrdWeaponSpec::focus("wand", "wand", WeaponClass::Wand, 0.38, false),
    SrdWeaponSpec::focus(
        "arcane_focus_staff",
        "quarterstaff",
        WeaponClass::Staff,
        1.75,
        false,
    ),
    SrdWeaponSpec::focus(
        "druidic_focus_wooden_staff",
        "quarterstaff",
        WeaponClass::Staff,
        1.75,
        false,
    ),
    SrdWeaponSpec::focus("arcane_focus_wand", "wand", WeaponClass::Wand, 0.38, false),
    SrdWeaponSpec::focus(
        "druidic_focus_yew_wand",
        "wand",
        WeaponClass::Wand,
        0.38,
        false,
    ),
    SrdWeaponSpec::focus("arcane_focus_rod", "wand", WeaponClass::Wand, 0.42, false),
    SrdWeaponSpec::focus(
        "arcane_focus_crystal",
        "wand",
        WeaponClass::Wand,
        0.24,
        true,
    ),
    SrdWeaponSpec::focus("arcane_focus_orb", "wand", WeaponClass::Wand, 0.24, true),
    SrdWeaponSpec::focus(
        "holy_symbol_reliquary",
        "wand",
        WeaponClass::Wand,
        0.24,
        true,
    ),
    SrdWeaponSpec::focus("holy_symbol_amulet", "wand", WeaponClass::Wand, 0.24, true),
    SrdWeaponSpec::focus("holy_symbol_emblem", "wand", WeaponClass::Wand, 0.24, true),
    SrdWeaponSpec::focus(
        "druidic_focus_sprig_of_mistletoe",
        "wand",
        WeaponClass::Wand,
        0.26,
        true,
    ),
    SrdWeaponSpec::focus("spellbook", "spellbook", WeaponClass::Shield, 0.30, true),
];

/// Looks up a closed SRD 5.2.1 weapon, shield, or focus specification by canonical ID (normalizing
/// ASCII case and hyphens `-` to underscores `_` at the parse boundary).
#[must_use]
pub fn srd_weapon_spec(raw: &str) -> Option<&'static SrdWeaponSpec> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return None;
    }
    let normalized = trimmed.to_ascii_lowercase().replace(['-', ' '], "_");
    SRD_WEAPON_SPECS
        .iter()
        .find(|spec| spec.id == normalized.as_str())
}

/// Returns the canonical snake_case SRD 5.2.1 weapon/shield/focus ID if `raw` matches a closed
/// catalog entry.
#[must_use]
pub fn canonical_weapon_id(raw: &str) -> Option<&'static str> {
    srd_weapon_spec(raw).map(|spec| spec.id)
}

/// Sanitizes a [`WeaponLoadout`] against the closed SRD 5.2.1 catalog, returning `None` when every
/// slot is empty or unknown.
#[must_use]
pub fn sanitize_loadout(raw: &WeaponLoadout) -> Option<WeaponLoadout> {
    let main_hand = raw
        .main_hand
        .as_deref()
        .and_then(canonical_weapon_id)
        .map(ToOwned::to_owned);
    let off_hand = raw
        .off_hand
        .as_deref()
        .and_then(canonical_weapon_id)
        .map(ToOwned::to_owned);
    let ranged = raw
        .ranged
        .as_deref()
        .and_then(canonical_weapon_id)
        .map(ToOwned::to_owned);
    let focus = raw
        .focus
        .as_deref()
        .and_then(canonical_weapon_id)
        .map(ToOwned::to_owned);
    let main_is_versatile = main_hand
        .as_deref()
        .and_then(srd_weapon_spec)
        .is_some_and(|spec| spec.is_versatile);
    let versatile_two_handed = raw.versatile_two_handed && main_is_versatile && off_hand.is_none();
    let cleaned = WeaponLoadout {
        main_hand,
        off_hand,
        ranged,
        focus,
        versatile_two_handed,
    };
    (!cleaned.is_empty()).then_some(cleaned)
}

/// Deterministically builds a [`WeaponLoadout`] from structured canonical SRD weapon IDs, an
/// optional shield flag, and an optional canonical focus ID (zero keyword matching).
#[must_use]
pub fn build_loadout_from_ids(
    attack_ids: &[&str],
    has_shield: bool,
    focus_id: Option<&str>,
) -> Option<WeaponLoadout> {
    let specs: Vec<&'static SrdWeaponSpec> = attack_ids
        .iter()
        .filter_map(|id| srd_weapon_spec(id))
        .collect();

    let mut melee_specs: Vec<&'static SrdWeaponSpec> = specs
        .iter()
        .copied()
        .filter(|spec| !spec.is_ranged && !spec.is_shield && !spec.is_focus)
        .collect();
    // Prefer heavy/two-handed or non-dagger primary melee weapons ahead of backup daggers/javelins.
    melee_specs.sort_by_key(|spec| {
        if spec.is_two_handed {
            0_u8
        } else if !spec.is_thrown && spec.class != WeaponClass::Dagger {
            1_u8
        } else if spec.class != WeaponClass::Dagger {
            2_u8
        } else {
            3_u8
        }
    });

    let main_spec = melee_specs.first().copied();
    let mut off_hand = has_shield.then(|| "shield".to_owned());
    if off_hand.is_none()
        && let Some(main) = main_spec
        && main.is_light
    {
        if let Some(second) = melee_specs
            .iter()
            .skip(1)
            .copied()
            .find(|spec| spec.is_light)
        {
            off_hand = Some(second.id.to_owned());
        } else if attack_ids
            .iter()
            .filter_map(|id| canonical_weapon_id(id))
            .filter(|&id| id == main.id)
            .count()
            >= 2
        {
            off_hand = Some(main.id.to_owned());
        }
    }

    let ranged_spec = specs
        .iter()
        .copied()
        .find(|spec| spec.is_ranged)
        .or_else(|| specs.iter().copied().find(|spec| spec.is_thrown));

    let main_hand = main_spec.map(|spec| spec.id.to_owned());
    let ranged = ranged_spec.map(|spec| spec.id.to_owned());
    let focus = focus_id
        .and_then(canonical_weapon_id)
        .map(ToOwned::to_owned);
    let versatile_two_handed =
        main_spec.is_some_and(|spec| spec.is_versatile) && off_hand.is_none();

    let loadout = WeaponLoadout {
        main_hand,
        off_hand,
        ranged,
        focus,
        versatile_two_handed,
    };
    (!loadout.is_empty()).then_some(loadout)
}

/// One normalized starter `.glb` mesh entry inside `assets/battle/weapons/manifest.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeaponMeshEntry {
    /// Relative `.glb` file path inside `assets/battle/weapons/` (e.g. `"longsword.glb"`).
    pub file: String,
    /// Baked grip, tip, blade-base, and bowstring metadata produced by
    /// `df_rig::normalize_weapon_glb`.
    pub meta: WeaponMeta,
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
    pub meta: WeaponMeta,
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

    /// Every allowlisted `.glb` file path named by this manifest.
    #[must_use]
    pub fn files(&self) -> Vec<&str> {
        self.meshes
            .values()
            .map(|entry| entry.file.as_str())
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
                meta,
            });
        }
        let (mesh_id, mesh_entry) = self.meshes.get_key_value(canonical)?;
        Some(ResolvedWeapon {
            mesh_id: mesh_id.as_str(),
            file: mesh_entry.file.as_str(),
            length_scale: 1.0,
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

/// Active combat weapon posture driving which loadout slots are drawn vs. stowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadoutStance {
    Melee,
    Ranged,
    Caster,
}

impl LoadoutStance {
    /// Initial stance at frame 0 derived from a combatant's closed [`AnimProfile`] and loadout.
    #[must_use]
    pub fn initial_for(profile: &AnimProfile, loadout: &WeaponLoadout) -> Self {
        let style = profile.anim_style.as_deref().and_then(AnimStyle::from_key);
        match style {
            Some(AnimStyle::Archer) if loadout.ranged.is_some() => Self::Ranged,
            Some(AnimStyle::ArcaneCaster | AnimStyle::DivineCaster) if loadout.focus.is_some() => {
                Self::Caster
            }
            _ if loadout.main_hand.is_some() || loadout.off_hand.is_some() => Self::Melee,
            _ if loadout.ranged.is_some() => Self::Ranged,
            _ if loadout.focus.is_some() => Self::Caster,
            _ => Self::Melee,
        }
    }

    /// Updates stance from a structured [`CueView`] (zero keyword matching).
    #[must_use]
    pub fn from_cue(cue: &CueView, current: Self) -> Self {
        if cue.spell.is_some()
            || matches!(
                cue.kind,
                CueKind::Caster | CueKind::Area | CueKind::Target | CueKind::Zone
            )
        {
            return Self::Caster;
        }
        match cue.kind {
            CueKind::Ranged => Self::Ranged,
            CueKind::Melee => Self::Melee,
            CueKind::Condition | CueKind::Teleport | CueKind::Summon => current,
            CueKind::Area | CueKind::Target | CueKind::Caster | CueKind::Zone => Self::Caster,
        }
    }
}

/// Which slot of [`WeaponLoadout`] produced a placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeaponSlotKind {
    MainHand,
    OffHand,
    Ranged,
    Focus,
}

/// How an attached weapon is coupled to its parent socket this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeaponUseMode {
    OneHanded,
    TwoHanded,
    Bow,
    Shield,
    Stowed,
    /// Second stowed item on `BackDiagonal`: mirrored `-32 deg` crossed-X angle and `-0.05 m` Z
    /// clearance so weapons never Z-fight on the back.
    StowedCrossedBack,
}

/// One weapon instance to draw on a combatant this frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeaponPlacement {
    pub slot: WeaponSlotKind,
    pub weapon_id: String,
    pub socket: WeaponSocket,
    pub mode: WeaponUseMode,
    pub is_primary_active: bool,
}

/// Per-frame state needed to resolve active and stowed sockets for a combatant's [`WeaponLoadout`].
#[derive(Debug, Clone, Copy)]
pub struct LoadoutContext<'a> {
    pub stance: LoadoutStance,
    pub anim_state: AnimState,
    pub active_attack_id: Option<&'a str>,
    /// True once a `Thrown` clip has passed `release_s`, hiding the thrown weapon from `RightHand`.
    pub thrown_released: bool,
    pub profile: &'a AnimProfile,
}

fn weapon_class_of(weapon_id: &str) -> WeaponClass {
    srd_weapon_spec(weapon_id).map_or(WeaponClass::OneHandedBlade, |spec| spec.class)
}

fn is_two_handed_weapon(weapon_id: &str, versatile_two_handed: bool) -> bool {
    if let Some(spec) = srd_weapon_spec(weapon_id) {
        return spec.is_two_handed || (spec.is_versatile && versatile_two_handed);
    }
    matches!(
        weapon_class_of(weapon_id),
        WeaponClass::TwoHandedBlade | WeaponClass::TwoHandedHafted | WeaponClass::Polearm
    )
}

fn stow_socket_for(weapon_id: &str, is_off_hand_slot: bool) -> WeaponSocket {
    let class = weapon_class_of(weapon_id);
    if is_off_hand_slot && class != WeaponClass::Shield {
        return WeaponSocket::RightHip;
    }
    class.default_stow_socket()
}

/// Resolves every visible active and stowed [`WeaponPlacement`] for `loadout` under `context`
/// (`planning/battle-weapon-rigging-architecture.md`, Section 5.3).
#[must_use]
pub fn resolve_loadout_placements(
    loadout: &WeaponLoadout,
    context: &LoadoutContext<'_>,
) -> Vec<WeaponPlacement> {
    let effective_stance = match context.anim_state {
        AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical | AnimState::Parry => {
            LoadoutStance::Melee
        }
        AnimState::Ranged | AnimState::Thrown => LoadoutStance::Ranged,
        AnimState::Cast => LoadoutStance::Caster,
        _ => context.stance,
    };

    let mut placements = Vec::with_capacity(4);
    let active_attack = context.active_attack_id.and_then(canonical_weapon_id);
    let main_id = loadout.main_hand.as_deref().and_then(canonical_weapon_id);
    let off_id = loadout.off_hand.as_deref().and_then(canonical_weapon_id);
    let ranged_id = loadout.ranged.as_deref().and_then(canonical_weapon_id);
    let focus_id = loadout.focus.as_deref().and_then(canonical_weapon_id);
    let duplicate_ranged = ranged_id.is_some() && ranged_id == main_id;

    match (context.anim_state, effective_stance) {
        (AnimState::Thrown, _) => {
            let thrown_id = active_attack
                .filter(|id| Some(*id) == ranged_id || Some(*id) == main_id)
                .or(ranged_id)
                .or(main_id);
            if let Some(id) = thrown_id
                && !context.thrown_released
            {
                let slot = if Some(id) == ranged_id {
                    WeaponSlotKind::Ranged
                } else {
                    WeaponSlotKind::MainHand
                };
                placements.push(WeaponPlacement {
                    slot,
                    weapon_id: id.to_owned(),
                    socket: WeaponSocket::RightHand,
                    mode: WeaponUseMode::OneHanded,
                    is_primary_active: true,
                });
            }
            if let Some(id) = main_id
                && Some(id) != thrown_id
            {
                placements.push(stowed(WeaponSlotKind::MainHand, id, false));
            }
            if let Some(id) = off_id {
                placements.push(stowed(WeaponSlotKind::OffHand, id, true));
            }
            if let Some(id) = ranged_id
                && !duplicate_ranged
                && Some(id) != thrown_id
            {
                placements.push(stowed(WeaponSlotKind::Ranged, id, false));
            }
            if let Some(id) = focus_id {
                placements.push(stowed(WeaponSlotKind::Focus, id, false));
            }
        }
        (_, LoadoutStance::Ranged) if ranged_id.is_some() => {
            if let Some(id) = ranged_id {
                let class = weapon_class_of(id);
                let (socket, mode) = match class {
                    WeaponClass::Bow => (WeaponSocket::LeftHand, WeaponUseMode::Bow),
                    WeaponClass::Crossbow if is_two_handed_weapon(id, false) => {
                        (WeaponSocket::RightHand, WeaponUseMode::TwoHanded)
                    }
                    _ => (WeaponSocket::RightHand, WeaponUseMode::OneHanded),
                };
                placements.push(WeaponPlacement {
                    slot: WeaponSlotKind::Ranged,
                    weapon_id: id.to_owned(),
                    socket,
                    mode,
                    is_primary_active: true,
                });
            }
            if let Some(id) = main_id
                && !duplicate_ranged
            {
                placements.push(stowed(WeaponSlotKind::MainHand, id, false));
            }
            if let Some(id) = off_id {
                placements.push(stowed(WeaponSlotKind::OffHand, id, true));
            }
            if let Some(id) = focus_id {
                placements.push(stowed(WeaponSlotKind::Focus, id, false));
            }
        }
        (_, LoadoutStance::Caster) => {
            let is_divine = context.profile.anim_style.as_deref() == Some("divine_caster");
            let mut right_occupied = false;
            let mut left_occupied = false;
            if let Some(id) = focus_id {
                let offhand = srd_weapon_spec(id).is_some_and(|spec| spec.offhand_focus);
                let socket = if offhand {
                    left_occupied = true;
                    WeaponSocket::LeftHand
                } else {
                    right_occupied = true;
                    WeaponSocket::RightHand
                };
                placements.push(WeaponPlacement {
                    slot: WeaponSlotKind::Focus,
                    weapon_id: id.to_owned(),
                    socket,
                    mode: WeaponUseMode::OneHanded,
                    is_primary_active: true,
                });
            }
            if let Some(id) = main_id {
                let main_is_2h = is_two_handed_weapon(id, loadout.versatile_two_handed);
                let has_shield = off_id == Some("shield");
                if !right_occupied && (main_is_2h || !has_shield || is_divine) {
                    // SRD 5.2.1: a caster may hold a 2H weapon in one hand while casting somatic
                    // components with the other hand.
                    placements.push(WeaponPlacement {
                        slot: WeaponSlotKind::MainHand,
                        weapon_id: id.to_owned(),
                        socket: WeaponSocket::RightHand,
                        mode: WeaponUseMode::OneHanded,
                        is_primary_active: focus_id.is_none(),
                    });
                } else {
                    placements.push(stowed(WeaponSlotKind::MainHand, id, false));
                }
            }
            if let Some(id) = off_id {
                if id == "shield" && !left_occupied {
                    placements.push(WeaponPlacement {
                        slot: WeaponSlotKind::OffHand,
                        weapon_id: id.to_owned(),
                        socket: WeaponSocket::LeftForearm,
                        mode: WeaponUseMode::Shield,
                        is_primary_active: false,
                    });
                } else {
                    placements.push(stowed(WeaponSlotKind::OffHand, id, true));
                }
            }
            if let Some(id) = ranged_id
                && !duplicate_ranged
            {
                placements.push(stowed(WeaponSlotKind::Ranged, id, false));
            }
        }
        _ => {
            let main_is_2h = main_id.is_some_and(|id| {
                is_two_handed_weapon(id, loadout.versatile_two_handed) && off_id.is_none()
            });
            if let Some(id) = main_id {
                let mode = if main_is_2h {
                    WeaponUseMode::TwoHanded
                } else {
                    WeaponUseMode::OneHanded
                };
                placements.push(WeaponPlacement {
                    slot: WeaponSlotKind::MainHand,
                    weapon_id: id.to_owned(),
                    socket: WeaponSocket::RightHand,
                    mode,
                    is_primary_active: true,
                });
            }
            if let Some(id) = off_id {
                if !main_is_2h {
                    let (socket, mode) = if weapon_class_of(id) == WeaponClass::Shield {
                        (WeaponSocket::LeftForearm, WeaponUseMode::Shield)
                    } else {
                        (WeaponSocket::LeftHand, WeaponUseMode::OneHanded)
                    };
                    placements.push(WeaponPlacement {
                        slot: WeaponSlotKind::OffHand,
                        weapon_id: id.to_owned(),
                        socket,
                        mode,
                        is_primary_active: main_id.is_none(),
                    });
                } else {
                    placements.push(stowed(WeaponSlotKind::OffHand, id, true));
                }
            }
            if let Some(id) = ranged_id
                && !duplicate_ranged
            {
                placements.push(stowed(WeaponSlotKind::Ranged, id, false));
            }
            if let Some(id) = focus_id {
                placements.push(stowed(WeaponSlotKind::Focus, id, false));
            }
        }
    }

    resolve_back_stow_conflicts(&mut placements);
    placements
}

fn stowed(slot: WeaponSlotKind, weapon_id: &str, is_off_hand_slot: bool) -> WeaponPlacement {
    WeaponPlacement {
        slot,
        weapon_id: weapon_id.to_owned(),
        socket: stow_socket_for(weapon_id, is_off_hand_slot),
        mode: WeaponUseMode::Stowed,
        is_primary_active: false,
    }
}

/// Ensures two stowed weapons sharing `BackDiagonal` cross in an X instead of overlapping.
fn resolve_back_stow_conflicts(placements: &mut [WeaponPlacement]) {
    let mut diagonal_used = false;
    for placement in placements {
        if placement.mode == WeaponUseMode::Stowed && placement.socket == WeaponSocket::BackDiagonal
        {
            if diagonal_used {
                placement.mode = WeaponUseMode::StowedCrossedBack;
            } else {
                diagonal_used = true;
            }
        }
    }
}

/// Live world-space VFX anchors for a combatant's active primary weapon (metres).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponAnchors {
    pub grip_world_pos: [f32; 3],
    pub blade_base_world_pos: [f32; 3],
    pub tip_world_pos: [f32; 3],
}

/// Live world-space bowstring endpoints for an active bow (`top -> nock -> bottom`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BowstringDraw {
    pub top: [f32; 3],
    pub nock: [f32; 3],
    pub bottom: [f32; 3],
    pub is_drawing: bool,
}

/// One timestamped blade edge sample for live swept swing ribbons.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponTrailSample {
    pub blade_base: [f32; 3],
    pub tip: [f32; 3],
    pub at_ms: f64,
}

/// Fixed-capacity ring buffer of recent blade positions for one combatant (`MAX_TRAIL_SAMPLES`).
#[derive(Debug, Clone, Default)]
pub struct WeaponTrail {
    samples: Vec<WeaponTrailSample>,
}

impl WeaponTrail {
    /// Records one `(blade_base, tip)` sample at `at_ms`, evicting the oldest beyond
    /// [`MAX_TRAIL_SAMPLES`].
    pub fn push(&mut self, blade_base: [f32; 3], tip: [f32; 3], at_ms: f64) {
        if self.samples.len() >= MAX_TRAIL_SAMPLES {
            self.samples.remove(0);
        }
        self.samples.push(WeaponTrailSample {
            blade_base,
            tip,
            at_ms,
        });
    }

    /// Drops samples older than `max_age_ms` relative to `now_ms`.
    pub fn prune(&mut self, now_ms: f64, max_age_ms: f64) {
        self.samples
            .retain(|sample| now_ms - sample.at_ms <= max_age_ms && now_ms >= sample.at_ms);
    }

    /// Recorded samples, oldest first.
    #[must_use]
    pub fn samples(&self) -> &[WeaponTrailSample] {
        &self.samples
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }
}
