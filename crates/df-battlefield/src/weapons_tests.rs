use std::collections::BTreeMap;

use df_rig::{WeaponClass, WeaponMeta, WeaponSocket};

use crate::models::{AnimProfile, AnimState};
use crate::weapons::{
    LoadoutContext, LoadoutStance, MAX_TRAIL_SAMPLES, SRD_WEAPON_SPECS, STARTER_MESH_IDS,
    WeaponAliasEntry, WeaponManifest, WeaponManifestError, WeaponMeshEntry, WeaponSlotKind,
    WeaponTrail, WeaponUseMode, build_loadout_from_ids, canonical_weapon_id, is_safe_weapon_path,
    resolve_loadout_placements, sanitize_loadout, srd_weapon_spec,
};
use crate::wire::{CueKind, CueView, WeaponLoadout};

const ALL_38_SRD_WEAPONS: [&str; 38] = [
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
    "dart",
    "light_crossbow",
    "shortbow",
    "sling",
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
    "blowgun",
    "hand_crossbow",
    "heavy_crossbow",
    "longbow",
    "musket",
    "pistol",
];

fn sample_meta(id: &str, class: WeaponClass, length_m: f32) -> WeaponMeta {
    WeaponMeta {
        id: id.to_owned(),
        class,
        length_m,
        primary_grip_m: [0.0, 0.0, 0.0],
        secondary_grip_m: class.default_secondary_grip_m(),
        tip_offset_m: [0.0, length_m * 0.85, 0.0],
        blade_base_m: Some([0.0, 0.12, 0.0]),
        bowstring_top_m: (class == WeaponClass::Bow).then_some([0.0, length_m * 0.48, -0.18]),
        bowstring_bottom_m: (class == WeaponClass::Bow).then_some([0.0, -length_m * 0.48, -0.18]),
        bowstring_nock_m: (class == WeaponClass::Bow).then_some([0.0, 0.0, -0.18]),
        grip_cant_deg: class.grip_cant_deg(),
        clamp_offhand_ik: class.clamp_offhand_ik(),
        default_active_socket: class.default_active_socket(),
        default_stow_socket: class.default_stow_socket(),
    }
}

fn starter_manifest() -> WeaponManifest {
    let mut meshes = BTreeMap::new();
    for mesh_id in STARTER_MESH_IDS {
        let spec = srd_weapon_spec(mesh_id).expect("every starter mesh id has an SRD spec");
        meshes.insert(
            mesh_id.to_owned(),
            WeaponMeshEntry {
                file: format!("{mesh_id}.glb"),
                meta: sample_meta(mesh_id, spec.class, spec.length_m),
            },
        );
    }
    let aliases = WeaponManifest::aliases_for_meshes(&meshes);
    WeaponManifest { meshes, aliases }
}

fn cue(kind: CueKind, attack: Option<&str>, spell: Option<&str>, thrown: bool) -> CueView {
    CueView {
        kind,
        spell: spell.map(ToOwned::to_owned),
        attack: attack.map(ToOwned::to_owned),
        damage_type: None,
        condition: None,
        from: None,
        to: None,
        thrown,
        heavy: false,
        feature: None,
    }
}

#[test]
fn every_one_of_the_38_srd_weapons_plus_shield_and_foci_resolves_in_starter_manifest() {
    let manifest = starter_manifest();
    assert_eq!(manifest.validate(), Ok(()));
    assert_eq!(manifest.meshes.len(), 20);
    for id in ALL_38_SRD_WEAPONS {
        let spec = srd_weapon_spec(id).unwrap_or_else(|| panic!("missing SRD weapon {id}"));
        let resolved = manifest
            .resolve(id)
            .unwrap_or_else(|| panic!("starter manifest failed to resolve {id}"));
        assert_eq!(resolved.meta.class, spec.class, "class mismatch for {id}");
        assert!(
            (resolved.meta.length_m - spec.length_m).abs() < 1e-4,
            "length mismatch for {id}"
        );
        assert!(resolved.length_scale > 0.2 && resolved.length_scale <= 4.0);
    }
    for extra in [
        "shield",
        "arcane_focus_staff",
        "arcane_focus_wand",
        "arcane_focus_orb",
        "holy_symbol_amulet",
        "druidic_focus_wooden_staff",
        "spellbook",
    ] {
        assert!(manifest.resolve(extra).is_some(), "missing {extra}");
    }
    for spec in SRD_WEAPON_SPECS {
        assert!(
            STARTER_MESH_IDS.contains(&spec.starter_mesh),
            "spec {} points to unknown starter mesh {}",
            spec.id,
            spec.starter_mesh
        );
    }
}

#[test]
fn canonical_weapon_id_normalizes_hyphens_and_rejects_unknown_prose() {
    assert_eq!(
        canonical_weapon_id("light-crossbow"),
        Some("light_crossbow")
    );
    assert_eq!(canonical_weapon_id("War-Pick"), Some("war_pick"));
    assert_eq!(
        canonical_weapon_id("Arcane Focus Wand"),
        Some("arcane_focus_wand")
    );
    assert_eq!(canonical_weapon_id("flaming sword of doom"), None);
    assert_eq!(canonical_weapon_id(""), None);
}

#[test]
fn manifest_validation_rejects_empty_traversal_bad_length_and_dangling_alias() {
    let empty = WeaponManifest::default();
    assert_eq!(empty.validate(), Err(WeaponManifestError::EmptyMeshes));

    assert!(!is_safe_weapon_path("../escape.glb"));
    assert!(!is_safe_weapon_path("/abs/longsword.glb"));
    assert!(!is_safe_weapon_path("longsword.png"));
    assert!(!is_safe_weapon_path("a\\b.glb"));
    assert!(is_safe_weapon_path("longsword.glb"));

    let mut bad_path = starter_manifest();
    bad_path
        .meshes
        .get_mut("longsword")
        .expect("longsword")
        .file = "../evil.glb".to_owned();
    assert!(matches!(
        bad_path.validate(),
        Err(WeaponManifestError::InvalidPath { .. })
    ));

    let mut bad_len = starter_manifest();
    bad_len
        .meshes
        .get_mut("longsword")
        .expect("longsword")
        .meta
        .length_m = 0.0;
    assert!(matches!(
        bad_len.validate(),
        Err(WeaponManifestError::InvalidLength { .. })
    ));

    let mut dangling = starter_manifest();
    dangling.aliases.insert(
        "pike".to_owned(),
        WeaponAliasEntry {
            mesh: "missing_mesh".to_owned(),
            class: WeaponClass::Polearm,
            length_m: 2.5,
            grip_cant_deg: None,
            secondary_grip_m: None,
        },
    );
    assert_eq!(
        dangling.validate(),
        Err(WeaponManifestError::MissingAliasMesh {
            alias: "pike".to_owned(),
            mesh: "missing_mesh".to_owned(),
        })
    );
}

#[test]
fn build_loadout_handles_versatile_shield_dual_wield_and_ranged_deterministically() {
    let sword_and_board = build_loadout_from_ids(&["longsword", "javelin"], true, None)
        .expect("sword and board loadout");
    assert_eq!(sword_and_board.main_hand.as_deref(), Some("longsword"));
    assert_eq!(sword_and_board.off_hand.as_deref(), Some("shield"));
    assert_eq!(sword_and_board.ranged.as_deref(), Some("javelin"));
    assert!(!sword_and_board.versatile_two_handed);

    let versatile_2h =
        build_loadout_from_ids(&["longsword"], false, None).expect("versatile 2h loadout");
    assert_eq!(versatile_2h.main_hand.as_deref(), Some("longsword"));
    assert_eq!(versatile_2h.off_hand, None);
    assert!(versatile_2h.versatile_two_handed);

    let dual_ranger = build_loadout_from_ids(&["scimitar", "shortsword", "longbow"], false, None)
        .expect("dual ranger loadout");
    assert_eq!(dual_ranger.main_hand.as_deref(), Some("scimitar"));
    assert_eq!(dual_ranger.off_hand.as_deref(), Some("shortsword"));
    assert_eq!(dual_ranger.ranged.as_deref(), Some("longbow"));

    let two_daggers =
        build_loadout_from_ids(&["dagger", "dagger"], false, None).expect("two daggers loadout");
    assert_eq!(two_daggers.main_hand.as_deref(), Some("dagger"));
    assert_eq!(two_daggers.off_hand.as_deref(), Some("dagger"));

    assert_eq!(build_loadout_from_ids(&["bite", "claw"], false, None), None);
}

#[test]
fn sanitize_loadout_clears_invalid_ids_and_impossible_versatile_two_handed() {
    let dirty = WeaponLoadout {
        main_hand: Some("longsword".to_owned()),
        off_hand: Some("shield".to_owned()),
        ranged: Some("laser_rifle".to_owned()),
        focus: Some("arcane-focus-wand".to_owned()),
        versatile_two_handed: true,
    };
    let clean = sanitize_loadout(&dirty).expect("clean loadout");
    assert_eq!(clean.main_hand.as_deref(), Some("longsword"));
    assert_eq!(clean.off_hand.as_deref(), Some("shield"));
    assert_eq!(clean.ranged, None);
    assert_eq!(clean.focus.as_deref(), Some("arcane_focus_wand"));
    assert!(!clean.versatile_two_handed);
}

#[test]
fn dynamic_stance_swaps_between_melee_ranged_thrown_and_caster_and_resolves_back_conflicts() {
    let profile = AnimProfile {
        class_id: Some("ranger".to_owned()),
        species_id: Some("elf".to_owned()),
        anim_style: Some("archer".to_owned()),
    };
    let ranger = WeaponLoadout {
        main_hand: Some("scimitar".to_owned()),
        off_hand: Some("shortsword".to_owned()),
        ranged: Some("longbow".to_owned()),
        focus: None,
        versatile_two_handed: false,
    };
    assert_eq!(
        LoadoutStance::initial_for(&profile, &ranger),
        LoadoutStance::Ranged
    );

    // Ranged stance: bow active in LeftHand, melee blades stowed on hips.
    let ranged_places = resolve_loadout_placements(
        &ranger,
        &LoadoutContext {
            stance: LoadoutStance::Ranged,
            anim_state: AnimState::Ranged,
            active_attack_id: Some("longbow"),
            thrown_released: false,
            profile: &profile,
        },
    );
    let bow = ranged_places
        .iter()
        .find(|p| p.slot == WeaponSlotKind::Ranged)
        .expect("bow placed");
    assert_eq!(bow.socket, WeaponSocket::LeftHand);
    assert_eq!(bow.mode, WeaponUseMode::Bow);
    assert!(bow.is_primary_active);
    let main_stowed = ranged_places
        .iter()
        .find(|p| p.slot == WeaponSlotKind::MainHand)
        .expect("scimitar stowed");
    assert_eq!(main_stowed.socket, WeaponSocket::LeftHip);
    assert_eq!(main_stowed.mode, WeaponUseMode::Stowed);

    // Melee cue switches stance: dual-wield blades active, bow stowed on BackCenter.
    let melee_stance = LoadoutStance::from_cue(
        &cue(CueKind::Melee, Some("scimitar"), None, false),
        LoadoutStance::Ranged,
    );
    assert_eq!(melee_stance, LoadoutStance::Melee);
    let melee_places = resolve_loadout_placements(
        &ranger,
        &LoadoutContext {
            stance: melee_stance,
            anim_state: AnimState::Melee,
            active_attack_id: Some("scimitar"),
            thrown_released: false,
            profile: &profile,
        },
    );
    assert!(melee_places.iter().any(|p| {
        p.slot == WeaponSlotKind::MainHand
            && p.socket == WeaponSocket::RightHand
            && p.mode == WeaponUseMode::OneHanded
    }));
    assert!(melee_places.iter().any(|p| {
        p.slot == WeaponSlotKind::OffHand
            && p.socket == WeaponSocket::LeftHand
            && p.mode == WeaponUseMode::OneHanded
    }));
    assert!(melee_places.iter().any(|p| {
        p.slot == WeaponSlotKind::Ranged
            && p.socket == WeaponSocket::BackCenter
            && p.mode == WeaponUseMode::Stowed
    }));

    // Thrown weapon hides after release_s.
    let thrower = WeaponLoadout {
        main_hand: Some("longsword".to_owned()),
        off_hand: Some("shield".to_owned()),
        ranged: Some("javelin".to_owned()),
        focus: None,
        versatile_two_handed: false,
    };
    let before_release = resolve_loadout_placements(
        &thrower,
        &LoadoutContext {
            stance: LoadoutStance::Ranged,
            anim_state: AnimState::Thrown,
            active_attack_id: Some("javelin"),
            thrown_released: false,
            profile: &AnimProfile::default(),
        },
    );
    assert!(
        before_release
            .iter()
            .any(|p| p.weapon_id == "javelin" && p.is_primary_active)
    );
    let after_release = resolve_loadout_placements(
        &thrower,
        &LoadoutContext {
            stance: LoadoutStance::Ranged,
            anim_state: AnimState::Thrown,
            active_attack_id: Some("javelin"),
            thrown_released: true,
            profile: &AnimProfile::default(),
        },
    );
    assert!(!after_release.iter().any(|p| p.weapon_id == "javelin"));

    // Cast with 2H greatsword releases LeftHand (switches to 1H while casting).
    let eldritch_knight = WeaponLoadout {
        main_hand: Some("greatsword".to_owned()),
        off_hand: None,
        ranged: Some("light_crossbow".to_owned()),
        focus: Some("arcane_focus_wand".to_owned()),
        versatile_two_handed: false,
    };
    let cast_places = resolve_loadout_placements(
        &eldritch_knight,
        &LoadoutContext {
            stance: LoadoutStance::Caster,
            anim_state: AnimState::Cast,
            active_attack_id: None,
            thrown_released: false,
            profile: &AnimProfile::default(),
        },
    );
    // Focus occupies RightHand, so both greatsword and light_crossbow stow on BackDiagonal:
    // the second one must get StowedCrossedBack so they form a crossed X on the back.
    assert!(
        cast_places
            .iter()
            .any(|p| p.slot == WeaponSlotKind::Focus && p.socket == WeaponSocket::RightHand)
    );
    assert!(
        cast_places
            .iter()
            .any(|p| p.socket == WeaponSocket::BackDiagonal && p.mode == WeaponUseMode::Stowed)
    );
    assert!(cast_places.iter().any(|p| {
        p.socket == WeaponSocket::BackDiagonal && p.mode == WeaponUseMode::StowedCrossedBack
    }));
}

#[test]
fn weapon_trail_ring_buffer_bounds_samples_and_prunes_stale_entries() {
    let mut trail = WeaponTrail::default();
    for i in 0..(MAX_TRAIL_SAMPLES + 4) {
        trail.push([0.0, i as f32, 0.0], [1.0, i as f32, 0.0], i as f64 * 16.0);
    }
    assert_eq!(trail.samples().len(), MAX_TRAIL_SAMPLES);
    assert_eq!(trail.samples()[0].at_ms, 4.0 * 16.0);
    trail.prune(220.0, 50.0);
    assert!(trail.samples().iter().all(|s| 220.0 - s.at_ms <= 50.0));
}

#[test]
#[ignore = "offline starter weapon pack generator reading scratch/srd-weapons-compact"]
fn generate_normalized_starter_weapon_pack() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("workspace root");
    let compact_dir = workspace.join("scratch/srd-weapons-compact");
    let out_dir = workspace.join("assets/battle/weapons");
    std::fs::create_dir_all(&out_dir).expect("create assets/battle/weapons");

    let sources: [(&str, &str); 20] = [
        ("longsword", "longsword.glb"),
        ("shortsword", "shortsword.glb"),
        ("rapier", "rapier.glb"),
        ("scimitar", "scimitar.glb"),
        ("greatsword", "greatsword.glb"),
        ("dagger", "dagger.glb"),
        ("handaxe", "handaxe.glb"),
        ("battleaxe", "battleaxe.glb"),
        ("greataxe", "greataxe.glb"),
        ("warhammer", "warhammer.glb"),
        ("mace", "mace.glb"),
        ("maul", "maul.glb"),
        ("spear", "spear.glb"),
        ("halberd", "halberd.glb"),
        ("longbow", "longbow.glb"),
        ("light_crossbow", "crossbow_light.glb"),
        ("quarterstaff", "quarterstaff.glb"),
        ("wand", "wand.glb"),
        ("shield", "shield.glb"),
        ("spellbook", "spellbook.glb"),
    ];

    let mut meshes = BTreeMap::new();
    for (id, src_name) in sources {
        let spec = srd_weapon_spec(id).unwrap_or_else(|| panic!("no SRD spec for {id}"));
        let raw_path = compact_dir.join(src_name);
        let raw_bytes =
            std::fs::read(&raw_path).unwrap_or_else(|e| panic!("read {}: {e}", raw_path.display()));
        let (normalized_glb, mut meta) =
            df_rig::normalize_weapon_glb(&raw_bytes, spec.class, spec.length_m)
                .unwrap_or_else(|e| panic!("normalize {id}: {e}"));
        meta.id = id.to_owned();
        let verified = df_rig::RigidMesh::from_glb(&normalized_glb)
            .unwrap_or_else(|e| panic!("verify RigidMesh {id}: {e}"));
        assert!(
            !verified.positions.is_empty() && !verified.indices.is_empty(),
            "empty normalized mesh for {id}"
        );
        let out_file = format!("{id}.glb");
        std::fs::write(out_dir.join(&out_file), &normalized_glb)
            .unwrap_or_else(|e| panic!("write {out_file}: {e}"));
        meshes.insert(
            id.to_owned(),
            WeaponMeshEntry {
                file: out_file,
                meta,
            },
        );
    }

    let aliases = WeaponManifest::aliases_for_meshes(&meshes);
    let manifest = WeaponManifest { meshes, aliases };
    manifest
        .validate()
        .expect("generated manifest must validate");
    let json = serde_json::to_string_pretty(&manifest).expect("serialize manifest");
    std::fs::write(out_dir.join("manifest.json"), format!("{json}\n"))
        .expect("write manifest.json");
}

#[test]
fn shipped_starter_weapon_manifest_and_all_20_normalized_glbs_validate_and_load() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("workspace root");
    let dir = workspace.join("assets/battle/weapons");
    let manifest_bytes =
        std::fs::read(dir.join("manifest.json")).expect("read assets/battle/weapons/manifest.json");
    let manifest: WeaponManifest =
        serde_json::from_slice(&manifest_bytes).expect("parse weapons manifest");
    manifest.validate().expect("valid shipped weapons manifest");
    assert_eq!(manifest.meshes.len(), 20);
    for id in ALL_38_SRD_WEAPONS {
        assert!(
            manifest.resolve(id).is_some(),
            "shipped manifest must resolve SRD weapon {id}"
        );
    }
    assert!(manifest.resolve("shield").is_some());
    assert!(manifest.resolve("spellbook").is_some());
    assert!(manifest.resolve("arcane_focus_wand").is_some());
    for (mesh_id, entry) in &manifest.meshes {
        let bytes = std::fs::read(dir.join(&entry.file))
            .unwrap_or_else(|e| panic!("read {}: {e}", entry.file));
        let mesh = df_rig::RigidMesh::from_glb(&bytes)
            .unwrap_or_else(|e| panic!("RigidMesh::from_glb failed for {mesh_id}: {e}"));
        assert!(
            !mesh.positions.is_empty() && !mesh.indices.is_empty(),
            "empty mesh {mesh_id}"
        );
    }
}
