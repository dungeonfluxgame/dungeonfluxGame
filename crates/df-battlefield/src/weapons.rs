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

use df_rig::{
    Mat4, Quat, SOCKET_COUNT, SocketFrame, Transform, Vec3, WeaponClass, WeaponMeta, WeaponSocket,
    solve_two_hand_chord,
};

use crate::animator::BodyAnchors;
use crate::models::{AnimProfile, AnimState, AnimStyle};
use crate::wire::{CueKind, CueView, WeaponLoadout};

/// Number of canonical bespoke `.glb` meshes covering all 38 SRD 5.2.1 weapons, shield, and foci.
pub const STARTER_MESH_COUNT: usize = 48;
/// Maximum samples kept in a combatant's live weapon-swing VFX trail ring buffer (~160 ms @ 60fps).
pub const MAX_TRAIL_SAMPLES: usize = 10;
/// Maximum allowed weapon length in metres when validating manifest entries.
const MAXIMUM_WEAPON_LENGTH_M: f32 = 20.0;
/// Minimum allowed weapon length in metres when validating manifest entries.
const MINIMUM_WEAPON_LENGTH_M: f32 = 0.05;

/// Canonical bespoke mesh IDs generated for `assets/battle/weapons/`.
pub const STARTER_MESH_IDS: [&str; STARTER_MESH_COUNT] = [
    // Simple melee (10)
    "club",
    "dagger",
    "greatclub",
    "handaxe",
    "javelin",
    "light_hammer",
    "mace",
    "quarterstaff",
    "sickle",
    "spear",
    // Simple ranged (4)
    "dart",
    "light_crossbow",
    "shortbow",
    "sling",
    // Martial melee (18)
    "battleaxe",
    "flail",
    "glaive",
    "greataxe",
    "greatsword",
    "halberd",
    "lance",
    "longsword",
    "maul",
    "morningstar",
    "pike",
    "rapier",
    "scimitar",
    "shortsword",
    "trident",
    "warhammer",
    "war_pick",
    "whip",
    // Martial ranged (6)
    "blowgun",
    "hand_crossbow",
    "heavy_crossbow",
    "longbow",
    "musket",
    "pistol",
    // Shield (1)
    "shield",
    // Distinct spellcasting foci & tomes (9)
    "wand",
    "arcane_focus_staff",
    "druidic_focus_wooden_staff",
    "arcane_focus_rod",
    "arcane_focus_crystal",
    "arcane_focus_orb",
    "holy_symbol_reliquary",
    "druidic_focus_sprig_of_mistletoe",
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
        "club",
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
        "greatclub",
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
        "javelin",
        WeaponClass::Thrown,
        1.20,
        MeleeFlags::THROWN,
    ),
    SrdWeaponSpec::melee(
        "light_hammer",
        "light_hammer",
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
        "sickle",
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
        "dart",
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
        "shortbow",
        WeaponClass::Bow,
        1.20,
        false,
        false,
        true,
    ),
    SrdWeaponSpec::ranged(
        "sling",
        "sling",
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
        "flail",
        WeaponClass::OneHandedHafted,
        0.76,
        MeleeFlags::PLAIN,
    ),
    SrdWeaponSpec::melee(
        "glaive",
        "glaive",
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
        "lance",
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
        "morningstar",
        WeaponClass::OneHandedHafted,
        0.78,
        MeleeFlags::PLAIN,
    ),
    SrdWeaponSpec::melee(
        "pike",
        "pike",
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
        "trident",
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
        "war_pick",
        WeaponClass::OneHandedHafted,
        0.74,
        MeleeFlags::VERSATILE,
    ),
    SrdWeaponSpec::melee(
        "whip",
        "whip",
        WeaponClass::OneHandedBlade,
        0.36,
        MeleeFlags::PLAIN,
    ),
    // Martial ranged weapons (6)
    SrdWeaponSpec::ranged(
        "blowgun",
        "blowgun",
        WeaponClass::Wand,
        0.70,
        false,
        false,
        false,
    ),
    SrdWeaponSpec::ranged(
        "hand_crossbow",
        "hand_crossbow",
        WeaponClass::Crossbow,
        0.42,
        true,
        false,
        false,
    ),
    SrdWeaponSpec::ranged(
        "heavy_crossbow",
        "heavy_crossbow",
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
        "musket",
        WeaponClass::Crossbow,
        1.18,
        false,
        false,
        true,
    ),
    SrdWeaponSpec::ranged(
        "pistol",
        "pistol",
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
    // Spellcasting foci & tomes (13)
    SrdWeaponSpec::focus("wand", "wand", WeaponClass::Wand, 0.38, false),
    SrdWeaponSpec::focus(
        "arcane_focus_staff",
        "arcane_focus_staff",
        WeaponClass::Staff,
        1.75,
        false,
    ),
    SrdWeaponSpec::focus(
        "druidic_focus_wooden_staff",
        "druidic_focus_wooden_staff",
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
    SrdWeaponSpec::focus(
        "arcane_focus_rod",
        "arcane_focus_rod",
        WeaponClass::Wand,
        0.42,
        false,
    ),
    SrdWeaponSpec::focus(
        "arcane_focus_crystal",
        "arcane_focus_crystal",
        WeaponClass::Wand,
        0.24,
        true,
    ),
    SrdWeaponSpec::focus(
        "arcane_focus_orb",
        "arcane_focus_orb",
        WeaponClass::Wand,
        0.24,
        true,
    ),
    SrdWeaponSpec::focus(
        "holy_symbol_reliquary",
        "holy_symbol_reliquary",
        WeaponClass::Wand,
        0.24,
        true,
    ),
    SrdWeaponSpec::focus(
        "holy_symbol_amulet",
        "holy_symbol_reliquary",
        WeaponClass::Wand,
        0.24,
        true,
    ),
    SrdWeaponSpec::focus(
        "holy_symbol_emblem",
        "holy_symbol_reliquary",
        WeaponClass::Wand,
        0.24,
        true,
    ),
    SrdWeaponSpec::focus(
        "druidic_focus_sprig_of_mistletoe",
        "druidic_focus_sprig_of_mistletoe",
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

/// The tallest a staff is drawn, in its wielder's heights (a Small wielder's size-band weapon
/// scale would otherwise stand it over their head).
pub const STAFF_MOST_HEIGHTS: f32 = 1.1;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WeaponSlotKind {
    /// An extra attack prop not represented by any of the four inventory slots.
    Action,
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
    /// Second stowed item on `BackDiagonal`: leaned the other way ([`back_stow_frame`]) and
    /// [`CROSSED_STOW_CLEARANCE_M`] further out so weapons cross in an X and never Z-fight.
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

/// A versatile prop retains its mesh and inventory class. Its current
/// placement selects the motion and hand constraints together.
pub(crate) fn grip_class(class: WeaponClass, both: bool) -> WeaponClass {
    match (class, both) {
        (WeaponClass::OneHandedHafted, true) => WeaponClass::TwoHandedHafted,
        (WeaponClass::OneHandedBlade, true) => WeaponClass::TwoHandedBlade,
        _ => class,
    }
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

/// Whether `weapon_id` is a long haft held in both hands whenever the off hand is free: a staff
/// or polearm is never carried one-handed at the hip.
fn is_long_haft(weapon_id: &str) -> bool {
    matches!(
        weapon_class_of(weapon_id),
        WeaponClass::Staff | WeaponClass::Polearm
    )
}

fn stow_socket_for(weapon_id: &str, is_off_hand_slot: bool) -> WeaponSocket {
    let class = weapon_class_of(weapon_id);
    // Long thrown props share the polearm sling. The generic hip
    // socket would run the lower half across the hem of a cloak.
    if class == WeaponClass::Thrown
        && srd_weapon_spec(weapon_id).is_some_and(|spec| spec.length_m >= 0.90)
    {
        return WeaponSocket::BackDiagonal;
    }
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
        AnimState::Melee | AnimState::MeleeHeavy | AnimState::Critical => LoadoutStance::Melee,
        AnimState::Ranged | AnimState::Thrown => LoadoutStance::Ranged,
        AnimState::Cast => LoadoutStance::Caster,
        _ => context.stance,
    };

    let mut placements = Vec::with_capacity(4);
    let unarmed = context.active_attack_id.is_some_and(|id| {
        ["unarmed", "unarmed_strike", "unarmed strike"]
            .iter()
            .any(|key| id.eq_ignore_ascii_case(key))
    }) && matches!(effective_stance, LoadoutStance::Melee);
    let active_attack = context.active_attack_id.and_then(canonical_weapon_id);
    let main_id = loadout.main_hand.as_deref().and_then(canonical_weapon_id);
    let off_id = loadout.off_hand.as_deref().and_then(canonical_weapon_id);
    let ranged_id = loadout.ranged.as_deref().and_then(canonical_weapon_id);
    let focus_id = loadout.focus.as_deref().and_then(canonical_weapon_id);
    let duplicate_ranged = ranged_id.is_some() && ranged_id == main_id;

    // The inventory may list the active melee prop in its ranged slot (e.g. a
    // javelin beside a greatsword). Follow the attack cue for both rendering and
    // animation. Only a true throw loses the prop at the release frame.
    let backup = active_attack
        .and_then(srd_weapon_spec)
        .is_some_and(|spec| spec.is_thrown)
        && match effective_stance {
            LoadoutStance::Melee => active_attack != main_id,
            LoadoutStance::Ranged => active_attack != ranged_id,
            LoadoutStance::Caster => false,
        };
    let requested_bow = active_attack.filter(|id| {
        srd_weapon_spec(id)
            .is_some_and(|spec| matches!(spec.class, WeaponClass::Bow | WeaponClass::Crossbow))
    });
    match (context.anim_state, effective_stance) {
        (state, _) if state == AnimState::Thrown || backup => {
            let thrown_id = active_attack.or(ranged_id).or(main_id);
            if let Some(id) = thrown_id
                && (state != AnimState::Thrown || !context.thrown_released)
            {
                // A fighter can carry a sword and bow and still attack with a
                // third prop. Drawn instances are keyed by slot, so a stowed
                // sword must never overwrite that prop's mesh and transform.
                let slot = if Some(id) == ranged_id {
                    WeaponSlotKind::Ranged
                } else if Some(id) == main_id {
                    WeaponSlotKind::MainHand
                } else {
                    WeaponSlotKind::Action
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
            if let Some(id) = off_id
                && Some(id) != thrown_id
            {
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
        (_, LoadoutStance::Ranged) if requested_bow.or(ranged_id).is_some() => {
            if let Some(id) = requested_bow.or(ranged_id) {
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
            // SRD 5.2.1: a staff is an arcane focus itself. Drawn, a staff or polearm is held in
            // both hands, casting included, and a separate focus rides on the hip.
            let haft_in_both = main_id.is_some_and(is_long_haft) && off_id.is_none();
            if let Some(id) = focus_id
                && haft_in_both
            {
                placements.push(stowed(WeaponSlotKind::Focus, id, false));
            } else if let Some(id) = focus_id {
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
                    // SRD 5.2.1: a caster may hold any other 2H weapon in one hand while
                    // casting somatic components with the other.
                    placements.push(WeaponPlacement {
                        slot: WeaponSlotKind::MainHand,
                        weapon_id: id.to_owned(),
                        socket: WeaponSocket::RightHand,
                        mode: if haft_in_both {
                            WeaponUseMode::TwoHanded
                        } else {
                            WeaponUseMode::OneHanded
                        },
                        is_primary_active: focus_id.is_none() || haft_in_both,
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
            // The feed can name a third melee item outside the display loadout.
            // Keep that cue through anticipation and recovery, with the inventory
            // item in its own stowed slot. The next cue selects afresh.
            let alternate = active_attack.filter(|id| {
                Some(*id) != main_id
                    && Some(*id) != off_id
                    && srd_weapon_spec(id)
                        .is_some_and(|s| !s.is_ranged && !s.is_focus && !s.is_shield)
            });
            let drawn = alternate.or(main_id);
            let main_is_2h = drawn.is_some_and(|id| {
                (is_two_handed_weapon(id, loadout.versatile_two_handed) || is_long_haft(id))
                    && (off_id.is_none() || srd_weapon_spec(id).is_some_and(|s| s.is_two_handed))
            });
            if alternate.is_some()
                && let Some(id) = main_id
            {
                placements.push(stowed(WeaponSlotKind::MainHand, id, false));
            }
            if let Some(id) = drawn {
                let mode = if main_is_2h {
                    WeaponUseMode::TwoHanded
                } else {
                    WeaponUseMode::OneHanded
                };
                placements.push(WeaponPlacement {
                    slot: if alternate.is_some() {
                        WeaponSlotKind::Action
                    } else {
                        WeaponSlotKind::MainHand
                    },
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
                        is_primary_active: drawn.is_none(),
                    });
                } else {
                    placements.push(stowed(WeaponSlotKind::OffHand, id, true));
                }
            }
            if let Some(id) = ranged_id
                && Some(id) != drawn
                && !duplicate_ranged
            {
                placements.push(stowed(WeaponSlotKind::Ranged, id, false));
            }
            if let Some(id) = focus_id {
                placements.push(stowed(WeaponSlotKind::Focus, id, false));
            }
        }
    }

    // A fallen figure draws no weapon: nothing in its hands, on its back or at its hips lies
    // under, across or through the body on the floor.
    if matches!(
        context.anim_state,
        AnimState::Death | AnimState::Down | AnimState::Prone
    ) {
        placements.clear();
    }
    if unarmed {
        // A free hand is a stow, not an inventory removal.
        at_rest(&mut placements);
    } else {
        resolve_back_stow_conflicts(&mut placements);
    }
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

/// Return carried props to their wardrobe sockets after the battle.
pub fn at_rest(items: &mut [WeaponPlacement]) {
    for item in items.iter_mut() {
        item.socket = stow_socket_for(&item.weapon_id, item.slot == WeaponSlotKind::OffHand);
        item.mode = WeaponUseMode::Stowed;
        item.is_primary_active = false;
    }
    resolve_back_stow_conflicts(items);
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

/// How far (metres) a stowed weapon may stand above its wielder's crown.
pub const STOW_ABOVE_CROWN_M: f32 = 0.15;
/// Extra distance out from the back of the second of two crossed back weapons.
pub const CROSSED_STOW_CLEARANCE_M: f32 = 0.05;
/// A back weapon leans at least this far off vertical, so it reads as slung, not a pole.
const STOW_LEAST_LEAN_DEG: f32 = 40.0;
/// ... and at most this far, so even a pike stays a diagonal, not a shelf.
const STOW_MOST_LEAN_DEG: f32 = 75.0;
/// A slung bow leans this far off the spine: along the back, not out past the shoulder.
pub const STOW_BOW_LEAN_DEG: f32 = 28.0;
/// How far (metres) a stowed weapon's lower end stays above the floor.
pub const STOW_ABOVE_FLOOR_M: f32 = 0.05;
/// The margin (mesh metres, times the drawn scale) a stowed weapon's ends keep inside its
/// window, for its mesh beyond them.
const STOW_MESH_MARGIN_M: f32 = 0.10;
/// Steps of a half turn in the plane of the back tried for a weapon slung on a stooped back
/// ([`back_stow_frame`]).
const STOW_LEAN_STEPS: usize = 48;
/// The most a turned sling may run fore and aft: its unit axis along the way the wielder faces.
const STOW_MOST_FORE_AFT: f32 = 0.5;
/// What a radian of turn costs against a sling's run fore and aft when no turn keeps within
/// [`STOW_MOST_FORE_AFT`] ([`back_stow_frame`] on a back stooped flat).
const STOW_TURN_COST: f32 = 0.05;
/// `WeaponSocket::BackDiagonal`'s canonical basis is `BackCenter`'s turned this far about the
/// back's outward axis (`df_rig::socket`); undoing it gives the upright back frame.
const BACK_DIAGONAL_TURN_DEG: f32 = 148.0;
/// Slack (metres) beyond a weapon's grip spacing within which the clip's two palms hold it
/// two-handed; further apart, the clip is not gripping it with both hands.
pub const TWO_HAND_SLACK_M: f32 = 0.15;
/// How far (metres) behind the chest an off-hand target may lie before reaching it would
/// twist the arm behind the back.
const OFFHAND_BEHIND_CHEST_M: f32 = 0.05;
/// How far in front of the upper chest, and below it, the off hand holds a two-handed weapon the
/// clip lets go of ([`guard_point`]), metres for a figure [`CAPSULE_HEIGHT_M`] tall.
const GUARD_FORWARD_M: f32 = 0.30;
const GUARD_BELOW_CHEST_M: f32 = 0.20;
/// The share of the straight left arm the off hand reaches to take a grip (the arm IK's own
/// reach is 0.992 of it).
const OFFHAND_REACH_SHARE: f32 = 0.97;
/// Shaft directions about the right hand tried when neither the clip's grip nor the guard's is
/// one the off hand can take ([`two_hand_hold`]).
pub const GRIP_DIRECTIONS: usize = 256;
/// How far (metres) past [`GUARD_REACH_M`] a two-handed hold's tip may stand: the bisection's
/// own tolerance.
const REACH_SLACK_M: f32 = 0.005;
/// Steps from the weapon hand toward the guard point tried by [`weapon_hand_pull`].
pub const PULL_STEPS: usize = 8;
/// Halvings that refine a discrete pick (a [`GRIP_DIRECTIONS`] shaft direction, a
/// [`PULL_STEPS`] step) to the edge of what the off hand can take, so the hold moves smoothly
/// as the clip does instead of snapping from one pick to the next.
const PICK_HALVINGS: usize = 12;
/// How much further than the least pull that takes a grip [`weapon_hand_pull`] moves the weapon
/// hand (a share of the way to the guard point), so the arm IK's own small miss still leaves it
/// a grip the off hand can take.
const PULL_MARGIN: f32 = 0.25 / PULL_STEPS as f32;
/// How far across the floor from where it stands a figure on guard holds a weapon's tip: well
/// inside its own 1.524 m square, so a long blade never stands in a neighbour's.
pub const GUARD_REACH_M: f32 = 0.72;
/// Halvings of the swing toward vertical in [`within_reach`].
const REACH_HALVINGS: usize = 16;

/// The world matrix of a weapon drawn at `frame`: `scale` along its length and `scale` times
/// `girth` ([`WeaponMeshEntry::girth`]) across it (its long axis is mesh `+Z` for a crossbow,
/// `+Y` otherwise).
#[must_use]
pub fn weapon_matrix(frame: SocketFrame, scale: f32, girth: [f32; 2], class: WeaponClass) -> Mat4 {
    let [across_x, across_other] = girth.map(|share| share * scale);
    let scale = if class == WeaponClass::Crossbow {
        Vec3::new(across_x, across_other, scale)
    } else {
        Vec3::new(across_x, scale, across_other)
    };
    Transform {
        translation: frame.origin,
        rotation: frame.rotation,
        scale,
    }
    .matrix()
}

/// `meta`'s tip as drawn with `girth` across it ([`weapon_matrix`]), in mesh metres along it.
#[must_use]
pub fn drawn_tip(meta: &WeaponMeta, girth: [f32; 2]) -> Vec3 {
    let [x, y, z] = meta.tip_offset_m;
    if meta.class == WeaponClass::Crossbow {
        Vec3::new(x * girth[0], y * girth[1], z)
    } else {
        Vec3::new(x * girth[0], y, z * girth[1])
    }
}

/// The catalogue describes the envelope of a head. Its furthest two
/// coordinates can belong to different vertices, leaving a contact in air.
/// Cache the nearest real point on the leading edge of each loaded mesh.
/// Keep the envelope for lengths, stow, hand sizing and body clearance.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn haft_edge(meta: &WeaponMeta, positions: &[[f32; 3]]) -> Option<[f32; 3]> {
    if grip_class(meta.class, true) != WeaponClass::TwoHandedHafted {
        return None;
    }
    let tip = Vec3::from_array(meta.tip_offset_m);
    let across = Vec3::new(tip.x, 0., tip.z);
    let direction = across.normalized()?;
    let score = |p: Vec3| (p - tip).dot(p - tip);
    positions
        .iter()
        .copied()
        .map(Vec3::from_array)
        .filter(|p| p.y >= tip.y * 0.55 && p.dot(direction) >= across.length() * 0.65)
        .min_by(|a, b| score(*a).total_cmp(&score(*b)))
        .map(Vec3::to_array)
}

/// The middle and half length (mesh metres) of `meta`'s mesh along its long axis.
fn stow_span(meta: &WeaponMeta) -> (f32, f32) {
    let half = meta.length_m * 0.5;
    let middle = match (meta.class, meta.bowstring_top_m, meta.bowstring_bottom_m) {
        (WeaponClass::Bow, Some(top), Some(bottom)) => (top[1] + bottom[1]) * 0.5,
        (WeaponClass::Crossbow, _, _) => meta.tip_offset_m[2] - half,
        _ => meta.tip_offset_m[1] - half,
    };
    (middle, half)
}

/// Where a weapon slung on the back at `back` (the `socket` frame, `BackDiagonal` or
/// `BackCenter`) is drawn: centred on the socket, leaned across the back far enough that its
/// upper end stays within [`STOW_ABOVE_CROWN_M`] of `room.crown_y` (a bow leans only
/// [`STOW_BOW_LEAN_DEG`] and slides down instead) and its lower end
/// [`STOW_ABOVE_FLOOR_M`] above `room.floor_y` (a stooped back that stands it taller than that
/// turns it across the back, never fore and aft along `room.forward`, and slides it along until
/// it fits), blades hilt-up, heads and bows up, a crossbow's stock laid along the lean; the
/// `crossed` second weapon leans the other way,
/// [`CROSSED_STOW_CLEARANCE_M`] further out. A shield or book hangs flat and upright.
/// `meta.length_m` is the drawn length in mesh metres times `scale`.
#[must_use]
pub fn back_stow_frame(
    back: SocketFrame,
    socket: WeaponSocket,
    crossed: bool,
    meta: &WeaponMeta,
    scale: f32,
    room: &SlingRoom,
) -> SocketFrame {
    let SlingRoom {
        crown_y,
        floor_y,
        forward,
    } = *room;
    let out_axis = Vec3::new(0.0, 0.0, 1.0);
    let upright = if socket == WeaponSocket::BackDiagonal {
        (back.rotation * Quat::from_axis_angle(out_axis, -BACK_DIAGONAL_TURN_DEG.to_radians()))
            .normalized()
    } else {
        back.rotation
    };
    if meta.class == WeaponClass::Shield {
        return SocketFrame {
            origin: back.origin,
            rotation: upright,
        };
    }
    let (middle, half) = stow_span(meta);
    let half_m = half * scale;
    let room = crown_y + STOW_ABOVE_CROWN_M - back.origin.y;
    let least = STOW_LEAST_LEAN_DEG.to_radians();
    // A bow hangs close along the spine (slid down the back to clear the crown), never out to
    // the side like a rod.
    let lean = if meta.class == WeaponClass::Bow {
        STOW_BOW_LEAN_DEG.to_radians()
    } else if half_m > 1e-3 {
        (room / half_m)
            .clamp(-1.0, 1.0)
            .acos()
            .clamp(least, STOW_MOST_LEAN_DEG.to_radians())
    } else {
        least
    };
    let side = if crossed { -1.0 } else { 1.0 };
    // A deep forward bend flattens the back. Turn the sling across
    // the shoulder blades in that plane, preserving its attachment and
    // avoiding a long horizontal projection behind a crouching figure.
    let lean = if meta.class == WeaponClass::Bow {
        let bend = upright.rotate(out_axis).y.abs();
        let u = ((bend - 0.48) / 0.44).clamp(0., 1.);
        lean + 0.54 * u * u * (3. - 2. * u)
    } else {
        lean
    };
    let mut rotation = upright * Quat::from_axis_angle(out_axis, side * lean);
    if matches!(
        meta.class,
        WeaponClass::OneHandedBlade | WeaponClass::TwoHandedBlade | WeaponClass::Dagger
    ) {
        rotation = rotation * Quat::from_axis_angle(out_axis, std::f32::consts::PI);
    }
    let long_axis = if meta.class == WeaponClass::Crossbow {
        rotation = rotation
            * Quat::from_axis_angle(Vec3::new(1.0, 0.0, 0.0), -std::f32::consts::FRAC_PI_2);
        Vec3::new(0.0, 0.0, 1.0)
    } else {
        Vec3::UP
    };
    let rotation = rotation.normalized();
    let clearance = if crossed {
        CROSSED_STOW_CLEARANCE_M
    } else {
        0.0
    };
    let out = upright.rotate(out_axis) * clearance;
    let placed = |rotation: Quat| {
        let origin = back.origin - rotation.rotate(long_axis) * (middle * scale) + out;
        let (bottom, top) = weapon_ends(meta)
            .into_iter()
            .map(|end| (origin + rotation.rotate(end) * scale).y)
            .fold((f32::MAX, f32::MIN), |(low, high), y| {
                (low.min(y), high.max(y))
            });
        (origin, bottom, top)
    };
    // Its ends stay a margin inside the window, for the mesh beyond them (a bow's limbs, an
    // axe's head).
    let margin = STOW_MESH_MARGIN_M * scale;
    let ceiling = crown_y + STOW_ABOVE_CROWN_M - margin;
    // A long back sling follows the shoulder during a lunge. Keep its
    // lower end clear of the shins even when the actor ducks.
    let clearance = if matches!(meta.class, WeaponClass::Polearm | WeaponClass::Thrown) {
        ((crown_y - floor_y) * 0.245).clamp(STOW_ABOVE_FLOOR_M, 0.52)
    } else {
        STOW_ABOVE_FLOOR_M
    };
    let floor = floor_y + clearance + margin;
    let fits = |rotation: Quat| {
        let (_, bottom, top) = placed(rotation);
        top - bottom <= ceiling - floor
    };
    // A stooped or turned back can stand a weapon taller than the figure: it then turns
    // further in the plane of the back (toward the line of the shoulders), the least that fits.
    let back_out = upright.rotate(out_axis);
    let leaned = |extra: f32| (Quat::from_axis_angle(back_out, extra) * rotation).normalized();
    // The least turn that fits and still lies across the back (never running fore and aft
    // along the way the wielder faces, through the body), else the one most across it.
    let rotation = if fits(rotation) {
        rotation
    } else {
        let step = std::f32::consts::PI / STOW_LEAN_STEPS as f32;
        let turns = (1..STOW_LEAN_STEPS)
            .flat_map(|turn| [side * turn as f32 * step, -side * turn as f32 * step])
            .map(|turn| (turn, leaned(turn)))
            .filter(|&(_, rotation)| fits(rotation));
        let fore_aft = |rotation: Quat| rotation.rotate(long_axis).dot(forward).abs();
        turns
            .clone()
            .find(|&(_, rotation)| fore_aft(rotation) <= STOW_MOST_FORE_AFT)
            .or_else(|| {
                // A back stooped flat leaves no such turn: the one most across it.
                turns.min_by(|(a_turn, a), (b_turn, b)| {
                    (fore_aft(*a) + STOW_TURN_COST * a_turn.abs())
                        .total_cmp(&(fore_aft(*b) + STOW_TURN_COST * b_turn.abs()))
                })
            })
            .map_or(rotation, |(_, rotation)| rotation)
    };
    // ... and slides down the back under the ceiling, or up it off the floor.
    let (origin, bottom, top) = placed(rotation);
    // Slide a spare bow down toward shoulder level where space permits.
    // Keep the original lean during running and preserve the toe clearance.
    let shift = if matches!(meta.class, WeaponClass::Bow | WeaponClass::Crossbow) {
        let drop = if meta.class == WeaponClass::Crossbow {
            0.35
        } else {
            0.16
        };
        (crown_y - drop - top).min(0.).max(floor - bottom)
    } else if top > ceiling {
        ceiling - top
    } else {
        (floor - bottom).max(0.0)
    };
    // Sliding straight down through a pitched torso cuts through the back.
    // Follow its tangent and ease off the cosmetic offset in a deep bend.
    let slide = if matches!(meta.class, WeaponClass::Crossbow | WeaponClass::Bow) && shift < 0. {
        let normal = upright.rotate(out_axis);
        let weight = if meta.class == WeaponClass::Bow {
            // Keep a short slide along the spine even in a lunge. The
            // vertical component vanishes naturally as the back flattens.
            ((0.98 - normal.y.abs()) / 0.18).clamp(0., 1.)
        } else {
            ((0.52 - normal.y.abs()) / 0.24).clamp(0., 1.)
        };
        let clearance = (ceiling - top).min(0.);
        let travel = ((shift - clearance) * weight).max(-0.30 * scale);
        Vec3::UP * clearance + (Vec3::UP - normal * normal.y) * travel
    } else {
        Vec3::UP * shift
    };
    SocketFrame {
        origin: origin + slide,
        rotation,
    }
}

/// The room a weapon slung on a figure's back has ([`back_stow_frame`]): up to over its crown
/// at `crown_y`, down to over the floor at `floor_y` (world metres), and the level unit
/// `forward` it faces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlingRoom {
    pub crown_y: f32,
    pub floor_y: f32,
    pub forward: Vec3,
}

/// The height of a posed figure's crown: `crown_m` (its crown over its head joint standing
/// upright) along its neck as posed, from its upper `chest` up to its `head` joint; a stooped
/// or bowed head stands lower than its rest height.
#[must_use]
pub fn posed_crown_y(head: Vec3, chest: Vec3, crown_m: f32) -> f32 {
    let up = (head - chest).normalized().map_or(1.0, |up| up.y.max(0.0));
    head.y + crown_m * up
}

/// Whether palms at `right` and `left` hold a weapon whose off-hand grip sits
/// `secondary_grip_m` (mesh metres, times `scale`) from its primary grip: they are no further
/// apart than that spacing plus [`TWO_HAND_SLACK_M`]. A clip swinging one hand free fails, and
/// the weapon then follows the right hand alone instead of a chord through the body.
#[must_use]
pub fn hands_share_grip(right: Vec3, left: Vec3, secondary_grip_m: f32, scale: f32) -> bool {
    (right - left).length() <= secondary_grip_m.abs() * scale + TWO_HAND_SLACK_M
}

/// The off-hand grip of a weapon drawn at `frame`: `secondary_grip_m` (mesh metres, times
/// `scale`) along its shaft (+Y) from its primary grip.
#[must_use]
pub fn offhand_grip(frame: SocketFrame, secondary_grip_m: f32, scale: f32) -> Vec3 {
    frame.origin + frame.rotation.rotate(Vec3::UP) * (secondary_grip_m * scale)
}

/// How a weapon is held two-handed with palms at `right` and `left`: its frame as it is drawn
/// with `scale` and `girth` ([`settle_in_hand`]), its off-hand grip ([`offhand_grip`]) where
/// the off hand can take it ([`WielderBody::holds`]). The clip's own hold, along the chord
/// between the palms, when it holds it in both hands ([`hands_share_grip`]); otherwise the shaft
/// aimed from the right hand toward the guard point ([`WielderBody::guard`]), or else the one of
/// [`GRIP_DIRECTIONS`] shaft directions about the right hand whose grip is nearest it; on guard,
/// only a hold whose tip stays within [`GUARD_REACH_M`] of the wielder's square. A weapon whose
/// off hand only steadies it while the clip holds it (`meta.clamp_offhand_ik`, a crossbow) takes
/// only the clip's hold. `None` for a weapon with no off-hand grip, or none the off hand can take.
#[must_use]
pub fn two_hand_hold(
    right: SocketFrame,
    left: SocketFrame,
    meta: &WeaponMeta,
    scale: f32,
    girth: [f32; 2],
    body: &WielderBody,
) -> Option<SocketFrame> {
    let secondary = meta.secondary_grip_m?;
    // Settled, the shaft keeps the hands' edge: two holds settled to one shaft hold it alike,
    // whichever way each was swung there.
    let held_by = |shaft: SocketFrame| {
        let mut shaft = settle_in_hand(shaft, meta, scale, girth, body);
        if let Some(rotation) = hands_edge_rotation(shaft.rotation.rotate(Vec3::UP), right, left) {
            shaft.rotation = rotation;
        }
        (shaft, offhand_grip(shaft, secondary, scale))
    };
    // On guard its tip also stays within reach of the wielder's square ([`GUARD_REACH_M`]).
    let tip = drawn_tip(meta, girth);
    let takes = |(shaft, grip): (SocketFrame, Vec3)| {
        body.holds(grip)
            && body.on_guard_at.is_none_or(|centre| {
                let at = shaft.origin + shaft.rotation.rotate(tip) * scale - centre;
                at.x.hypot(at.z) <= GUARD_REACH_M + REACH_SLACK_M
            })
    };
    if hands_share_grip(right.origin, left.origin, secondary, scale) {
        let held = held_by(solve_two_hand_chord(right, left, secondary));
        if takes(held) || meta.clamp_offhand_ik {
            return Some(held.0);
        }
    } else if meta.clamp_offhand_ik {
        return None;
    }
    // The off-hand grip lies `secondary` along the shaft's +Y from the primary one.
    let aimed = |toward: Vec3| {
        held_by(SocketFrame {
            origin: right.origin,
            rotation: Quat::from_to(right.rotation.rotate(Vec3::UP), toward * secondary.signum())
                * right.rotation,
        })
    };
    let toward_guard = body.guard - right.origin;
    let guarded = aimed(toward_guard);
    if takes(guarded) {
        return Some(guarded.0);
    }
    // The grips the off hand reaches lie about the direction of its shoulder: the nearest to the
    // guard is on the way from the guard's direction toward the shoulder's, as little toward it
    // as takes.
    let toward = |from: Vec3, to: Vec3, share: f32| {
        from.lerp(to, share)
            .normalized()
            .or_else(|| to.normalized())
            .unwrap_or(Vec3::UP)
    };
    let (guard_way, shoulder_way) = (
        toward_guard.normalized().unwrap_or(Vec3::UP),
        (body.left_shoulder - right.origin)
            .normalized()
            .unwrap_or(Vec3::UP),
    );
    if takes(aimed(shoulder_way)) {
        let (mut refused, mut taken) = (0.0, 1.0);
        for _ in 0..PICK_HALVINGS {
            let middle = (refused + taken) * 0.5;
            if takes(aimed(toward(guard_way, shoulder_way, middle))) {
                taken = middle;
            } else {
                refused = middle;
            }
        }
        return Some(aimed(toward(guard_way, shoulder_way, taken)).0);
    }
    // Spread evenly over the sphere (a Fibonacci lattice).
    let golden = std::f32::consts::PI * (3.0 - 5.0_f32.sqrt());
    let (searched, _) = (0..GRIP_DIRECTIONS)
        .map(|index| {
            let y = 1.0 - 2.0 * (index as f32 + 0.5) / GRIP_DIRECTIONS as f32;
            let around = golden * index as f32;
            let flat = (1.0 - y * y).max(0.0).sqrt();
            let toward = Vec3::new(flat * around.cos(), y, flat * around.sin());
            (toward, aimed(toward))
        })
        .filter(|&(_, held)| takes(held))
        .min_by(|(_, (_, a)), (_, (_, b))| {
            (*a - body.guard)
                .length()
                .total_cmp(&(*b - body.guard).length())
        })?;
    // Then on from that direction toward the guard's, as far as the off hand still takes it.
    let (mut taken, mut refused) = (0.0, 1.0);
    for _ in 0..PICK_HALVINGS {
        let middle = (taken + refused) * 0.5;
        if takes(aimed(toward(searched, guard_way, middle))) {
            taken = middle;
        } else {
            refused = middle;
        }
    }
    Some(aimed(toward(searched, guard_way, taken)).0)
}

/// A weapon's rotation with its shaft (+Y) along `shaft` and its edge (+Z) the hands' edge
/// (`right`'s +Z, with `left`'s added as far as the two agree) square to it, much as
/// [`solve_two_hand_chord`] sets it; `None` for no shaft.
fn hands_edge_rotation(shaft: Vec3, right: SocketFrame, left: SocketFrame) -> Option<Quat> {
    let y = shaft.normalized()?;
    let square = |edge: Vec3| (edge - y * edge.dot(y)).normalized();
    let edge_r = right.rotation.rotate(Vec3::new(0.0, 0.0, 1.0));
    let edge_l = left.rotation.rotate(Vec3::new(0.0, 0.0, 1.0));
    // The off hand's edge counts as far as it agrees with the weapon hand's, so hands turned
    // opposite ways never flip the weapon over.
    let z = square(edge_r + edge_l * edge_r.dot(edge_l).max(0.0)).or_else(|| square(edge_r))?;
    Some(Quat::from_basis(y.cross(z).normalized()?, y, z))
}

/// Continuity between feasible guard choices, before the second palm is solved.
/// The dominant hand always stays on the live socket. Transport the previous
/// direction with the actor so a turn never leaves the prop trailing behind.
#[derive(Default)]
pub struct GuardMotion {
    last: Option<(Quat, Vec3, f64)>,
}

impl GuardMotion {
    pub fn smooth(
        &mut self,
        hold: SocketFrame,
        meta: &WeaponMeta,
        scale: f32,
        girth: [f32; 2],
        body: &WielderBody,
        now_ms: f64,
    ) -> SocketFrame {
        let mut result = hold;
        if let Some((rotation, forward, then)) = self.last
            && let Some(offset) = meta.secondary_grip_m
            && (0.0..180.).contains(&(now_ms - then))
        {
            let prior = Quat::from_to(forward, body.forward) * rotation;
            let dt = ((now_ms - then) * 0.001) as f32;
            let angle = prior.angle_to(hold.rotation).max(0.0001);
            let weight = (1. - (-13. * dt).exp()).min(1.35 * dt / angle);
            let candidate = settle_in_hand(
                SocketFrame {
                    origin: hold.origin,
                    rotation: prior.slerp(hold.rotation, weight),
                },
                meta,
                scale,
                girth,
                body,
            );
            if body.holds(offhand_grip(candidate, offset, scale))
                && body.on_guard_at.is_none_or(|centre| {
                    let tip = candidate.origin
                        + candidate.rotation.rotate(drawn_tip(meta, girth)) * scale
                        - centre;
                    tip.x.hypot(tip.z) <= GUARD_REACH_M + REACH_SLACK_M
                })
            {
                result = candidate;
            }
        }
        self.last = Some((result.rotation, body.forward, now_ms));
        result
    }
}

/// What a weapon drawn on a wielder keeps clear of and holds to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WielderBody {
    /// Its head, torso and pelvis ([`body_capsules`]).
    pub capsules: [BodyCapsule; 3],
    /// Its upper chest and level unit forward.
    pub chest: Vec3,
    pub forward: Vec3,
    /// Where its off hand holds a two-handed weapon the clip lets go of: in front of the upper
    /// chest, [`GUARD_FORWARD_M`] out and [`GUARD_BELOW_CHEST_M`] down, scaled to its height.
    pub guard: Vec3,
    /// Its left shoulder, and how far from it the left palm reaches (a little short of the
    /// straight arm).
    pub left_shoulder: Vec3,
    pub left_reach_m: f32,
    /// The ground point it stands on while it stands on guard (not striking, shooting or
    /// throwing), when a weapon in hand keeps its tip within [`GUARD_REACH_M`] of it
    /// (level), out of the squares beside it; `None` while it strikes.
    pub on_guard_at: Option<Vec3>,
}

impl WielderBody {
    /// The body of a wielder `height_m` tall facing level unit `forward`, posed with `anchors`,
    /// its pelvis between the hip sockets and its left palm at the left hand socket of
    /// `sockets`, on guard at `on_guard_at`; `None` without those sockets.
    #[must_use]
    pub fn new(
        anchors: &BodyAnchors,
        sockets: &[Option<SocketFrame>; SOCKET_COUNT],
        height_m: f32,
        forward: Vec3,
        on_guard_at: Option<Vec3>,
    ) -> Option<Self> {
        let left = sockets[WeaponSocket::LeftHip.index()]?;
        let right = sockets[WeaponSocket::RightHip.index()]?;
        let palm = sockets[WeaponSocket::LeftHand.index()]?.origin;
        let scale = height_m / CAPSULE_HEIGHT_M;
        let [head, chest, shoulder, elbow] = [
            anchors.head,
            anchors.chest,
            anchors.left_shoulder,
            anchors.left_elbow,
        ]
        .map(Vec3::from_array);
        Some(Self {
            capsules: body_capsules(head, chest, (left.origin + right.origin) * 0.5, height_m),
            chest,
            forward,
            guard: chest + forward * (GUARD_FORWARD_M * scale)
                - Vec3::UP * (GUARD_BELOW_CHEST_M * scale),
            left_shoulder: shoulder,
            left_reach_m: ((elbow - shoulder).length() + (palm - elbow).length())
                * OFFHAND_REACH_SHARE,
            on_guard_at,
        })
    }

    /// Whether the off hand can take a grip at `target`: within its reach, and in front of
    /// the body ([`offhand_target_in_front`]).
    #[must_use]
    pub fn holds(&self, target: Vec3) -> bool {
        (target - self.left_shoulder).length() <= self.left_reach_m
            && offhand_target_in_front(target, self.chest, self.forward)
    }
}

/// Whether a figure in `state` stands on guard, its weapon held in close ([`WielderBody`]).
#[must_use]
pub fn stands_on_guard(state: AnimState) -> bool {
    matches!(
        state,
        AnimState::Idle
            | AnimState::Walk
            | AnimState::Run
            | AnimState::Cast
            | AnimState::Dodge
            | AnimState::Hurt
    )
}

/// `frame` of a weapon in hand swung about its grip toward the nearer of straight up or down,
/// the least it takes, so its tip (`tip`, as drawn: [`drawn_tip`]) stands within `most_m` of
/// `centre` across the floor (or as near as straight up or down brings it).
#[must_use]
pub fn within_reach(
    frame: SocketFrame,
    tip: Vec3,
    scale: f32,
    centre: Vec3,
    most_m: f32,
) -> SocketFrame {
    let reach = |frame: SocketFrame| {
        let at = frame.origin + frame.rotation.rotate(tip) * scale - centre;
        at.x.hypot(at.z)
    };
    if reach(frame) <= most_m {
        return frame;
    }
    let along = frame.rotation.rotate(tip).normalized().unwrap_or(Vec3::UP);
    let vertical = if along.y >= 0.0 { Vec3::UP } else { -Vec3::UP };
    let to_vertical = Quat::from_to(along, vertical);
    let turned = |share: f32| SocketFrame {
        origin: frame.origin,
        rotation: (Quat::IDENTITY.slerp(to_vertical, share) * frame.rotation).normalized(),
    };
    if reach(turned(1.0)) > most_m {
        return turned(1.0);
    }
    let (mut out, mut within) = (0.0, 1.0);
    for _ in 0..REACH_HALVINGS {
        let middle = (out + within) * 0.5;
        if reach(turned(middle)) > most_m {
            out = middle;
        } else {
            within = middle;
        }
    }
    turned(within)
}

/// `frame` of a weapon in hand as it is drawn on `body` (`scale` along it, `girth` across:
/// [`weapon_matrix`]): held within reach on guard ([`within_reach`]), then swung clear of the
/// body ([`clear_of_body`]).
#[must_use]
pub fn settle_in_hand(
    frame: SocketFrame,
    meta: &WeaponMeta,
    scale: f32,
    girth: [f32; 2],
    body: &WielderBody,
) -> SocketFrame {
    let frame = match body.on_guard_at {
        Some(centre) => within_reach(frame, drawn_tip(meta, girth), scale, centre, GUARD_REACH_M),
        None => frame,
    };
    clear_of_body(frame, meta, scale, &body.capsules)
}

/// Where the weapon hand moves so the off hand can take a two-handed weapon it cannot take
/// from where the clip holds it ([`two_hand_hold`] finds none): the first of
/// [`PULL_STEPS`] even steps from the right palm `right` toward the guard point
/// ([`WielderBody::guard`]) from which it finds one. `None` for a weapon with no off-hand
/// grip, one whose off hand only steadies it while the clip holds it (`meta.clamp_offhand_ik`),
/// or when no step finds a grip.
#[must_use]
pub fn weapon_hand_pull(
    right: SocketFrame,
    left: SocketFrame,
    meta: &WeaponMeta,
    scale: f32,
    girth: [f32; 2],
    body: &WielderBody,
) -> Option<Vec3> {
    if meta.secondary_grip_m.is_none() || meta.clamp_offhand_ik {
        return None;
    }
    let pulled = |share: f32| right.origin.lerp(body.guard, share);
    let takes = |share: f32| {
        two_hand_hold(
            SocketFrame {
                origin: pulled(share),
                ..right
            },
            left,
            meta,
            scale,
            girth,
            body,
        )
        .is_some()
    };
    let step = (1..=PULL_STEPS).find(|&step| takes(step as f32 / PULL_STEPS as f32))?;
    // Then back from that step toward the one before, to the least pull that still takes it.
    let (mut refused, mut taken) = (
        (step - 1) as f32 / PULL_STEPS as f32,
        step as f32 / PULL_STEPS as f32,
    );
    for _ in 0..PICK_HALVINGS {
        let middle = (refused + taken) * 0.5;
        if takes(middle) {
            taken = middle;
        } else {
            refused = middle;
        }
    }
    // The margin eases in from nothing, so a hold that starts needing a pull starts it gently.
    let margin = PULL_MARGIN * (taken / PULL_MARGIN).min(1.0);
    // Keep a real buffer inside the feasible region. The coarse step can sit
    // exactly at the threshold and a retargeted palm can miss it by millimetres.
    let inset = (taken + margin * 2.).min(1.);
    Some(pulled(if takes(inset) {
        inset
    } else {
        step as f32 / PULL_STEPS as f32
    }))
}

/// Whether reaching the off hand to `target` keeps it in front of the body: no more than
/// [`OFFHAND_BEHIND_CHEST_M`] behind `chest` along the figure's `forward`.
#[must_use]
pub fn offhand_target_in_front(target: Vec3, chest: Vec3, forward: Vec3) -> bool {
    (target - chest).dot(forward) >= -OFFHAND_BEHIND_CHEST_M
}

/// `frame` swung about its grip, the least it takes, so the weapon from its grip out to
/// `reach_local` (mesh metres, times `scale`) passes no nearer than `radius` to `centre` (a
/// head or chest); unchanged when it already clears, or when its grip is inside the sphere.
#[must_use]
pub fn swing_clear(
    frame: SocketFrame,
    reach_local: Vec3,
    scale: f32,
    centre: Vec3,
    radius: f32,
) -> SocketFrame {
    let reach = frame.rotation.rotate(reach_local) * scale;
    let length = reach.length();
    let to_centre = centre - frame.origin;
    let distance = to_centre.length();
    let (Some(along), Some(toward)) = (reach.normalized(), to_centre.normalized()) else {
        return frame;
    };
    if distance <= radius || length < 1e-4 {
        return frame;
    }
    let cosine = along.dot(toward).clamp(-1.0, 1.0);
    // The weapon's nearest point to the centre: past its end, only its end can touch.
    let nearest = if cosine * distance >= length {
        (frame.origin + reach - centre).length()
    } else if cosine <= 0.0 {
        return frame;
    } else {
        distance * (1.0 - cosine * cosine).sqrt()
    };
    if nearest >= radius {
        return frame;
    }
    // The least angle off the centre that clears it: the tangent's, or, when the tangent point
    // lies past the weapon's end, the angle at which the end itself stands `radius` off (so the
    // swing grows from nothing as the end first touches, never a jump to the tangent).
    let tangent = (radius / distance).asin();
    let needed = if distance * tangent.cos() > length {
        ((length * length + distance * distance - radius * radius) / (2.0 * length * distance))
            .clamp(-1.0, 1.0)
            .acos()
    } else {
        tangent
    };
    let turn = needed - cosine.acos();
    let axis = toward
        .cross(along)
        .normalized()
        .or_else(|| toward.cross(Vec3::UP).normalized())
        .unwrap_or(Vec3::new(1.0, 0.0, 0.0));
    SocketFrame {
        origin: frame.origin,
        rotation: (Quat::from_axis_angle(axis, turn.max(0.0)) * frame.rotation).normalized(),
    }
}

/// The height the body capsules below are measured on; a figure's are scaled by its own.
const CAPSULE_HEIGHT_M: f32 = 1.75;
/// How far above the head joint (the base of the skull) the head's centre sits, metres.
const HEAD_CENTRE_ABOVE_M: f32 = 0.09;
const HEAD_RADIUS_M: f32 = 0.12;
const TORSO_RADIUS_M: f32 = 0.14;
const PELVIS_RADIUS_M: f32 = 0.16;
/// Half a weapon's thickness: a weapon clears a capsule when its axis passes this much wider.
pub const WEAPON_HALF_THICKNESS_M: f32 = 0.025;
/// Passes of [`clear_of_body`]: each one turns the weapon off the parts it still touches.
const CLEARANCE_PASSES: usize = 4;

/// The first slide out along the back tried for a slung weapon inside its wielder; doubled until
/// clear, scaling the search limit with the torso, then halving the interval.
const STOW_FIRST_SLIDE_M: f32 = 0.02;
const STOW_MOST_SLIDE_M: f32 = 0.64;
const STOW_SLIDE_HALVINGS: usize = 12;

/// A part of the body a weapon keeps clear of: the segment `from`-`to` (a sphere when they
/// meet) grown by `radius` metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyCapsule {
    pub from: Vec3,
    pub to: Vec3,
    pub radius: f32,
}

/// The head, torso and pelvis capsules of a figure `height_m` tall whose head joint, upper
/// chest and pelvis stand at `head`, `chest` and `pelvis` (world metres, the figure upright).
#[must_use]
pub fn body_capsules(head: Vec3, chest: Vec3, pelvis: Vec3, height_m: f32) -> [BodyCapsule; 3] {
    let scale = height_m / CAPSULE_HEIGHT_M;
    let head = head + Vec3::UP * (HEAD_CENTRE_ABOVE_M * scale);
    [
        BodyCapsule {
            from: head,
            to: head,
            radius: HEAD_RADIUS_M * scale,
        },
        BodyCapsule {
            from: pelvis,
            to: chest,
            radius: TORSO_RADIUS_M * scale,
        },
        BodyCapsule {
            from: pelvis,
            to: pelvis,
            radius: PELVIS_RADIUS_M * scale,
        },
    ]
}

/// The weapon's two ends from its grip, in mesh metres: its tip (or a bow's upper nock) and
/// its butt (a bow's lower nock), along its long axis.
#[must_use]
pub fn weapon_ends(meta: &WeaponMeta) -> [Vec3; 2] {
    if let (WeaponClass::Bow, Some(top), Some(bottom)) =
        (meta.class, meta.bowstring_top_m, meta.bowstring_bottom_m)
    {
        return [Vec3::from_array(top), Vec3::from_array(bottom)];
    }
    let tip = Vec3::from_array(meta.tip_offset_m);
    let butt = if meta.class == WeaponClass::Crossbow {
        Vec3::new(0.0, 0.0, meta.tip_offset_m[2] - meta.length_m)
    } else {
        Vec3::new(0.0, meta.tip_offset_m[1] - meta.length_m, 0.0)
    };
    [tip, butt]
}

/// The nearest points of segments `a0`-`a1` and `b0`-`b1`.
fn nearest_points(a0: Vec3, a1: Vec3, b0: Vec3, b1: Vec3) -> (Vec3, Vec3) {
    let (u, v, w) = (a1 - a0, b1 - b0, a0 - b0);
    let (a, b, c, d, e) = (u.dot(u), u.dot(v), v.dot(v), u.dot(w), v.dot(w));
    let denominator = a * c - b * b;
    let mut s = if denominator > 1e-9 {
        ((b * e - c * d) / denominator).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let t = if c > 1e-9 {
        ((b * s + e) / c).clamp(0.0, 1.0)
    } else {
        0.0
    };
    if a > 1e-9 {
        s = ((b * t - d) / a).clamp(0.0, 1.0);
    }
    (a0 + u * s, b0 + v * t)
}

/// How far (metres) the weapon drawn at `frame`, `scale` times its mesh, passes outside
/// `capsule`: the least distance from its axis (grip to either end) to the capsule's segment,
/// less the capsule's radius and [`WEAPON_HALF_THICKNESS_M`]; negative when they intersect.
#[must_use]
pub fn weapon_body_gap(
    frame: SocketFrame,
    meta: &WeaponMeta,
    scale: f32,
    capsule: &BodyCapsule,
) -> f32 {
    weapon_ends(meta)
        .into_iter()
        .map(|end| {
            let end = frame.origin + frame.rotation.rotate(end) * scale;
            let (on_weapon, on_body) = nearest_points(frame.origin, end, capsule.from, capsule.to);
            (on_weapon - on_body).length()
        })
        .fold(f32::MAX, f32::min)
        - capsule.radius
        - WEAPON_HALF_THICKNESS_M
}

/// `frame` swung about its grip, the least it takes, until the weapon (both ends) clears every
/// one of `capsules` ([`swing_clear`]); a grip inside a capsule (a hand on the hip) leaves that
/// capsule to the clip.
#[must_use]
pub fn clear_of_body(
    mut frame: SocketFrame,
    meta: &WeaponMeta,
    scale: f32,
    capsules: &[BodyCapsule],
) -> SocketFrame {
    for _ in 0..CLEARANCE_PASSES {
        for end in weapon_ends(meta) {
            for capsule in capsules {
                let far = frame.origin + frame.rotation.rotate(end) * scale;
                let (_, centre) = nearest_points(frame.origin, far, capsule.from, capsule.to);
                frame = swing_clear(
                    frame,
                    end,
                    scale,
                    centre,
                    capsule.radius + WEAPON_HALF_THICKNESS_M,
                );
            }
        }
    }
    frame
}

/// Outward direction of the posed back after the in-plane sling turn.
/// The stock of a crossbow received a further quarter turn about X.
pub(crate) fn sling_normal(frame: SocketFrame, class: WeaponClass) -> Vec3 {
    let local = if class == WeaponClass::Crossbow {
        -Vec3::UP
    } else {
        Vec3::new(0., 0., 1.)
    };
    frame.rotation.rotate(local)
}

/// `frame` kept clear of its wielder's `body`: a weapon in one or both hands settled as drawn
/// with `scale` and `girth` ([`settle_in_hand`]); a bow swung about its grip
/// ([`clear_of_body`]); one slung on the back moved straight out behind the wielder the least it
/// takes (to within a millimetre, with a size-dependent search limit). A shield or a
/// weapon at the hip left on its socket.
#[must_use]
pub fn body_clear_frame(
    frame: SocketFrame,
    mode: WeaponUseMode,
    socket: WeaponSocket,
    meta: &WeaponMeta,
    scale: f32,
    girth: [f32; 2],
    body: &WielderBody,
) -> SocketFrame {
    let capsules = &body.capsules;
    match mode {
        WeaponUseMode::OneHanded | WeaponUseMode::TwoHanded => {
            settle_in_hand(frame, meta, scale, girth, body)
        }
        WeaponUseMode::Bow => clear_of_body(frame, meta, scale, capsules),
        WeaponUseMode::Stowed | WeaponUseMode::StowedCrossedBack
            if matches!(
                socket,
                WeaponSocket::BackDiagonal | WeaponSocket::BackCenter
            ) =>
        {
            // Push away from the posed back. Moving opposite the actor's
            // heading drags the sling toward the hips during a deep bow.
            let back = sling_normal(frame, meta.class);
            let gap_at = |out: f32| {
                let moved = SocketFrame {
                    origin: frame.origin + back * out,
                    rotation: frame.rotation,
                };
                capsules
                    .iter()
                    .map(|capsule| weapon_body_gap(moved, meta, scale, capsule))
                    .fold(f32::MAX, f32::min)
            };
            if gap_at(0.0) >= 0.0 {
                return frame;
            }
            // The least slide that clears: bracketed by doubling, then halved down.
            // The back and the prop scale with the rig. The old fixed
            // bracket could end inside a large torso during a deep turn.
            let limit = STOW_MOST_SLIDE_M * (capsules[1].radius / TORSO_RADIUS_M).max(1.);
            let (mut inside, mut clear) = (0.0, STOW_FIRST_SLIDE_M);
            while clear < limit && gap_at(clear) < 0.0 {
                (inside, clear) = (clear, (clear * 2.0).min(limit));
            }
            for _ in 0..STOW_SLIDE_HALVINGS {
                let middle = (inside + clear) * 0.5;
                if gap_at(middle) < 0.0 {
                    inside = middle;
                } else {
                    clear = middle;
                }
            }
            SocketFrame {
                origin: frame.origin + back * clear,
                rotation: frame.rotation,
            }
        }
        WeaponUseMode::Shield | WeaponUseMode::Stowed | WeaponUseMode::StowedCrossedBack => frame,
    }
}

/// Where a weapon placed in `mode` on `socket` is drawn, from this frame's `sockets`, for every
/// mode but [`WeaponUseMode::Bow`] (aimed by `df_rig::solve_bow_aim`): two-handed on the chord
/// between the palms when they share its grip ([`hands_share_grip`]), else canted in the right
/// hand; one-handed canted in its hand; slung on the back by [`back_stow_frame`] between
/// the floor and crown of `room`; a shield or hip weapon on its socket. `None` without the socket.
#[must_use]
pub fn held_weapon_frame(
    mode: WeaponUseMode,
    socket: WeaponSocket,
    sockets: &[Option<SocketFrame>; SOCKET_COUNT],
    meta: &WeaponMeta,
    scale: f32,
    room: &SlingRoom,
) -> Option<SocketFrame> {
    let base = sockets[socket.index()]?;
    Some(match mode {
        WeaponUseMode::TwoHanded => {
            let right = sockets[WeaponSocket::RightHand.index()].unwrap_or(base);
            match (
                sockets[WeaponSocket::LeftHand.index()],
                meta.secondary_grip_m,
            ) {
                (Some(left), Some(secondary))
                    if hands_share_grip(right.origin, left.origin, secondary, scale) =>
                {
                    solve_two_hand_chord(right, left, secondary)
                }
                _ => right.with_grip_cant(meta.grip_cant_deg),
            }
        }
        WeaponUseMode::Stowed | WeaponUseMode::StowedCrossedBack
            if matches!(
                socket,
                WeaponSocket::BackDiagonal | WeaponSocket::BackCenter
            ) =>
        {
            back_stow_frame(
                base,
                socket,
                mode == WeaponUseMode::StowedCrossedBack,
                meta,
                scale,
                room,
            )
        }
        WeaponUseMode::OneHanded | WeaponUseMode::Bow => base.with_grip_cant(meta.grip_cant_deg),
        WeaponUseMode::Shield | WeaponUseMode::Stowed | WeaponUseMode::StowedCrossedBack => base,
    })
}

/// Whether `class` is a bladed weapon that emits a live blade-tip swing smear ribbon.
#[must_use]
pub const fn is_blade_class(class: WeaponClass) -> bool {
    matches!(
        class,
        WeaponClass::OneHandedBlade | WeaponClass::TwoHandedBlade | WeaponClass::Dagger
    )
}

/// Live world-space VFX anchors for a combatant's active primary weapon (metres).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponAnchors {
    pub grip_world_pos: [f32; 3],
    pub blade_base_world_pos: [f32; 3],
    pub tip_world_pos: [f32; 3],
}

/// One live swinging blade's world-space hilt-to-tip positions for this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BladeSwingSample {
    pub slot: WeaponSlotKind,
    pub blade_base_world_pos: [f32; 3],
    pub tip_world_pos: [f32; 3],
    pub at_ms: f64,
}

/// Live world-space bowstring endpoints for an active bow (`top -> nock -> bottom`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BowstringDraw {
    pub seq: u64,
    pub arrow_direction: [f32; 3],
    pub top: [f32; 3],
    pub nock: [f32; 3],
    pub bottom: [f32; 3],
    pub is_drawing: bool,
}

impl BowstringDraw {
    /// World origin of the same arrow mesh that will be drawn in flight.
    pub fn arrow_origin(&self) -> [f32; 3] {
        let tail = crate::projectiles::tail_offset(crate::vfx::Model::Arrow).unwrap_or_default();
        std::array::from_fn(|i| self.nock[i] - tail * self.arrow_direction[i])
    }
}

/// One timestamped blade edge sample for live swept swing ribbons.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponTrailSample {
    pub blade_base: [f32; 3],
    pub tip: [f32; 3],
    pub at_ms: f64,
}

/// Fixed-capacity ring buffer of recent blade positions for one combatant (`MAX_TRAIL_SAMPLES`).
#[derive(Debug, Clone, PartialEq, Default)]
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
