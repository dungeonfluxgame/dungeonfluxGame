//! Closed SRD 5.2.1 weapon, shield, and spellcasting focus catalog and loadout builders.

use df_rig::WeaponClass;

use crate::wire::WeaponLoadout;

/// Number of canonical bespoke `.glb` meshes covering all 38 SRD 5.2.1 weapons, shield, and foci.
pub const STARTER_MESH_COUNT: usize = 48;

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
    let clean = |slot: &Option<String>| {
        slot.as_deref()
            .and_then(canonical_weapon_id)
            .map(ToOwned::to_owned)
    };
    let main_hand = clean(&raw.main_hand);
    let off_hand = clean(&raw.off_hand);
    let ranged = clean(&raw.ranged);
    let focus = clean(&raw.focus);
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

/// Whether `class` is a bladed weapon that emits a live blade-tip swing smear ribbon.
#[must_use]
pub const fn is_blade_class(class: WeaponClass) -> bool {
    matches!(
        class,
        WeaponClass::OneHandedBlade | WeaponClass::TwoHandedBlade | WeaponClass::Dagger
    )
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
