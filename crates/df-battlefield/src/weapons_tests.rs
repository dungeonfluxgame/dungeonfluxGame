use std::collections::BTreeMap;

use df_rig::{Quat, SocketFrame, Vec3, WeaponClass, WeaponMeta, WeaponSocket};

use crate::models::{AnimProfile, AnimState};
use crate::weapons::{
    LoadoutContext, LoadoutStance, MAX_TRAIL_SAMPLES, SRD_WEAPON_SPECS, STARTER_MESH_IDS,
    STOW_ABOVE_CROWN_M, SlingRoom, WeaponAliasEntry, WeaponManifest, WeaponManifestError,
    WeaponMeshEntry, WeaponSlotKind, WeaponTrail, WeaponUseMode, back_stow_frame,
    build_loadout_from_ids, canonical_weapon_id, hands_share_grip, is_safe_weapon_path,
    offhand_target_in_front, resolve_loadout_placements, sanitize_loadout, srd_weapon_spec,
    swing_clear, weapon_matrix,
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
        primary_handle_half_m: None,
        secondary_handle_half_m: None,
        handle_run_m: None,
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
                high_poly_file: Some(format!("high/{mesh_id}.glb")),
                meta: sample_meta(mesh_id, spec.class, spec.length_m),
                girth: None,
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
    assert_eq!(manifest.meshes.len(), 48);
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
fn an_extra_attack_prop_has_its_own_gpu_instance_with_both_inventory_slots_full() {
    let hero = build_loadout_from_ids(&["greatsword", "longbow", "javelin"], false, None).unwrap();
    let items = resolve_loadout_placements(
        &hero,
        &LoadoutContext {
            anim_state: AnimState::Melee,
            stance: LoadoutStance::Melee,
            active_attack_id: Some("javelin"),
            thrown_released: false,
            profile: &AnimProfile::default(),
        },
    );
    assert_eq!(items.len(), 3);
    for (i, item) in items.iter().enumerate() {
        assert!(!items[..i].iter().any(|prior| prior.slot == item.slot));
        assert_eq!(item.is_primary_active, item.weapon_id == "javelin");
    }
}

#[test]
fn a_secondary_melee_attack_uses_its_cued_prop_and_keeps_it_through_contact() {
    let hero = build_loadout_from_ids(&["greatsword", "javelin"], false, None).unwrap();
    let profile = AnimProfile::default();
    for (anim_state, thrown_released, present) in [
        (AnimState::Melee, false, true),
        (AnimState::Melee, true, true),
        (AnimState::Thrown, false, true),
        (AnimState::Thrown, true, false),
    ] {
        let items = resolve_loadout_placements(
            &hero,
            &LoadoutContext {
                anim_state,
                stance: LoadoutStance::Melee,
                active_attack_id: Some("javelin"),
                thrown_released,
                profile: &profile,
            },
        );
        assert_eq!(
            items.iter().filter(|p| p.weapon_id == "javelin").count(),
            usize::from(present)
        );
        assert_eq!(
            items
                .iter()
                .find(|p| p.is_primary_active)
                .map(|p| p.weapon_id.as_str()),
            present.then_some("javelin")
        );
        assert!(
            items
                .iter()
                .any(|p| p.weapon_id == "greatsword" && p.mode == WeaponUseMode::Stowed)
        );
    }
}

#[test]
fn secondary_melee_cue_swaps_the_held_prop_and_preserves_inventory() {
    let profile = AnimProfile::default();
    let hero = audit_loadout(Some("greatsword"), None, Some("shortbow"), None);
    for anim_state in [AnimState::Idle, AnimState::Melee, AnimState::Hurt] {
        for (id, mode) in [
            ("flail", WeaponUseMode::OneHanded),
            ("greatsword", WeaponUseMode::TwoHanded),
        ] {
            let items = resolve_loadout_placements(
                &hero,
                &LoadoutContext {
                    anim_state,
                    stance: LoadoutStance::Melee,
                    active_attack_id: Some(id),
                    thrown_released: false,
                    profile: &profile,
                },
            );
            assert_eq!(items.iter().filter(|p| p.is_primary_active).count(), 1);
            assert!(items.iter().any(|p| p.is_primary_active
                && p.weapon_id == id
                && p.mode == mode
                && p.socket == WeaponSocket::RightHand));
            assert!(
                items
                    .iter()
                    .any(|p| p.weapon_id == "shortbow" && p.mode == WeaponUseMode::Stowed)
            );
            if id == "flail" {
                assert!(
                    items
                        .iter()
                        .any(|p| p.weapon_id == "greatsword" && p.mode == WeaponUseMode::Stowed)
                );
            }
            for (i, item) in items.iter().enumerate() {
                assert!(!items[..i].iter().any(|other| other.slot == item.slot));
            }
        }
    }
}

#[test]
fn cued_bow_remains_active_during_reaction_and_recovery() {
    let profile = AnimProfile::default();
    let hero = audit_loadout(Some("shortsword"), None, Some("shortbow"), None);
    for anim_state in [
        AnimState::Ranged,
        AnimState::Hurt,
        AnimState::Parry,
        AnimState::Idle,
    ] {
        let items = resolve_loadout_placements(
            &hero,
            &LoadoutContext {
                anim_state,
                stance: LoadoutStance::Ranged,
                active_attack_id: Some("longbow"),
                thrown_released: false,
                profile: &profile,
            },
        );
        assert!(items.iter().any(|p| p.weapon_id == "longbow"
            && p.socket == WeaponSocket::LeftHand
            && p.is_primary_active));
        assert!(
            items
                .iter()
                .any(|p| p.weapon_id == "shortsword" && p.mode == WeaponUseMode::Stowed)
        );
    }
}

#[test]
fn guard_branch_change_keeps_the_live_hand_and_damps_the_turn() {
    use crate::weapons::{GuardMotion, WielderBody, body_capsules, offhand_grip};
    let manifest = shipped_manifest();
    let prop = manifest.resolve("greataxe").unwrap();
    let chest = Vec3::new(0., 1.31, 0.);
    // This prop's secondary offset points down by 0.367 m. Both original
    // and next frame must each start inside this actor's actual arm reach.
    let hand = Vec3::new(0., 1.20, 0.40);
    let body = WielderBody {
        capsules: body_capsules(Vec3::UP * 1.6, chest, Vec3::UP * 0.88, 1.8),
        chest,
        forward: Vec3::new(0., 0., 1.),
        guard: hand,
        left_shoulder: chest + Vec3::new(0.16, 0., 0.),
        left_reach_m: 0.78,
        on_guard_at: Some(Vec3::ZERO),
    };
    let mut motion = GuardMotion::default();
    let mut solve = |origin, rotation, ms| {
        motion.smooth(
            SocketFrame { origin, rotation },
            &prop.meta,
            1.,
            prop.girth,
            &body,
            ms,
        )
    };
    let first = solve(hand, Quat::IDENTITY, 0.);
    assert!(body.holds(offhand_grip(first, prop.meta.secondary_grip_m.unwrap(), 1.)));
    let moved = hand + Vec3::new(0.002, 0., 0.);
    let branch = Quat::from_axis_angle(Vec3::new(0., 0., 1.), 0.35);
    let next = solve(moved, branch, 33.);
    assert_eq!(next.origin, moved);
    assert!(body.holds(offhand_grip(next, prop.meta.secondary_grip_m.unwrap(), 1.)));
    assert!(next.rotation.angle_to(first.rotation).to_degrees() < 3.);
    assert!(next.rotation.angle_to(first.rotation) > 0.);
    // After a scene break never ease from a stale pose.
    let fresh = solve(moved, branch, 400.);
    assert_eq!(fresh.rotation, branch);
}

#[test]
fn a_long_thrown_prop_uses_the_back_sling_but_a_dart_stays_at_the_hip() {
    for (item, socket) in [
        ("javelin", WeaponSocket::BackDiagonal),
        ("dart", WeaponSocket::LeftHip),
    ] {
        let loadout = audit_loadout(Some("greatclub"), None, Some(item), None);
        let placements = resolve_loadout_placements(
            &loadout,
            &LoadoutContext {
                stance: LoadoutStance::Melee,
                anim_state: AnimState::Idle,
                active_attack_id: None,
                thrown_released: false,
                profile: &AnimProfile::default(),
            },
        );
        let stowed = placements.iter().find(|p| p.weapon_id == item).unwrap();
        assert_eq!(stowed.mode, WeaponUseMode::Stowed);
        assert_eq!(stowed.socket, socket);
    }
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
                high_poly_file: None,
                meta,
                girth: None,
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
    assert_eq!(manifest.meshes.len(), 48);
    for id in ALL_38_SRD_WEAPONS {
        let resolved = manifest
            .resolve(id)
            .unwrap_or_else(|| panic!("shipped manifest must resolve SRD weapon {id}"));
        assert_eq!(
            resolved.mesh_id, id,
            "every SRD weapon must resolve to its own bespoke mesh, got {} for {id}",
            resolved.mesh_id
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
        assert!(
            mesh.base_colour.is_some()
                && mesh.normal_map.is_some()
                && mesh.metallic_roughness.is_some(),
            "low-poly {mesh_id} missing PBR texture maps"
        );
        let high_rel = entry
            .high_poly_file
            .as_deref()
            .unwrap_or_else(|| panic!("missing high_poly_file for {mesh_id}"));
        let high_bytes =
            std::fs::read(dir.join(high_rel)).unwrap_or_else(|e| panic!("read {high_rel}: {e}"));
        let high_mesh = df_rig::RigidMesh::from_glb(&high_bytes)
            .unwrap_or_else(|e| panic!("RigidMesh::from_glb failed for high {mesh_id}: {e}"));
        if crate::weapons::grip_class(entry.meta.class, true) == WeaponClass::TwoHandedHafted {
            let mut edges = [Vec3::ZERO; 2];
            for (edge, lod) in edges.iter_mut().zip([&mesh, &high_mesh]) {
                let p = crate::weapons::haft_edge(&entry.meta, &lod.positions)
                    .unwrap_or_else(|| panic!("{mesh_id} has no leading contact"));
                assert!(lod.positions.contains(&p));
                *edge = Vec3::from_array(p);
            }
            let gap = (edges[0] - edges[1]).length();
            assert!(
                gap < entry.meta.length_m * 0.04,
                "{mesh_id} changes its contact by {gap} m between levels of detail"
            );
        }
        assert!(
            high_mesh.indices.len() > mesh.indices.len(),
            "high-poly {mesh_id} ({}) should have more indices than low-poly ({})",
            high_mesh.indices.len(),
            mesh.indices.len()
        );
        assert!(
            high_mesh.base_colour.is_some()
                && high_mesh.normal_map.is_some()
                && high_mesh.metallic_roughness.is_some(),
            "high-poly {mesh_id} missing PBR texture maps"
        );
    }
}

fn shipped_manifest() -> WeaponManifest {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/battle/weapons/manifest.json");
    serde_json::from_slice(&std::fs::read(path).expect("the weapon manifest"))
        .expect("the weapon manifest reads")
}

/// The standard back frame of a figure facing `+Z`: `BackCenter`'s canonical basis.
fn back_center(origin: Vec3) -> SocketFrame {
    SocketFrame {
        origin,
        rotation: Quat::from_basis(
            Vec3::new(-1.0, 0.0, 0.0),
            Vec3::UP,
            Vec3::new(0.0, 0.0, -1.0),
        ),
    }
}

#[test]
fn a_slung_weapon_leans_across_the_back_a_bow_along_the_spine_and_none_stands_far_over_the_head() {
    let manifest = shipped_manifest();
    // A 1.75 m figure: crown at 1.75 m, back socket at 1.35 m, 0.15 m behind its spine.
    let crown_y = 1.75;
    let room = SlingRoom {
        crown_y,
        floor_y: 0.0,
        forward: Vec3::new(0.0, 0.0, 1.0),
    };
    let back = back_center(Vec3::new(0.0, 1.35, -0.15));
    for id in [
        "longbow",
        "quarterstaff",
        "spear",
        "javelin",
        "halberd",
        "pike",
        "greatsword",
        "light_crossbow",
    ] {
        let resolved = manifest.resolve(id).expect("a starter weapon");
        let scale = resolved.length_scale;
        let meta = &resolved.meta;
        for crossed in [false, true] {
            let frame =
                back_stow_frame(back, WeaponSocket::BackCenter, crossed, meta, scale, &room);
            let along = if meta.class == WeaponClass::Crossbow {
                Vec3::new(0.0, 0.0, 1.0)
            } else {
                Vec3::UP
            };
            let axis = frame.rotation.rotate(along);
            let lean = axis.y.abs().acos().to_degrees();
            // A bow hangs along the spine; anything else leans across the back.
            if meta.class == WeaponClass::Bow {
                assert!(lean <= 35.0, "{id}: leans {lean} deg off the spine");
            } else {
                assert!((39.0..=76.0).contains(&lean), "{id}: leans {lean} deg");
            }
            // Its ends stay under the cap over the crown and off the floor.
            let ends = crate::weapons::weapon_ends(meta)
                .map(|end| (frame.origin + frame.rotation.rotate(end) * scale).y);
            let (bottom, top) = (ends[0].min(ends[1]), ends[0].max(ends[1]));
            assert!(
                top <= crown_y + STOW_ABOVE_CROWN_M + 1e-3,
                "{id}: tops out {} m over the crown",
                top - crown_y
            );
            assert!(bottom >= 0.05, "{id}: hangs {bottom} m off the floor");
            if matches!(meta.class, WeaponClass::Polearm | WeaponClass::Thrown) {
                assert!(
                    bottom >= 0.24 * crown_y,
                    "{id}: stowed shaft at shin level {bottom}"
                );
            }
            // It hangs against the back: its axis lies in the back's plane.
            assert!(
                axis.z.abs() < 1e-3,
                "{id}: pokes out of the back {}",
                axis.z
            );
        }
        let one = back_stow_frame(back, WeaponSocket::BackCenter, false, meta, scale, &room);
        let two = back_stow_frame(back, WeaponSocket::BackCenter, true, meta, scale, &room);
        assert!(
            one.rotation.rotate(Vec3::UP).x * two.rotation.rotate(Vec3::UP).x <= 1e-3,
            "{id}: two slung weapons cross in an X"
        );
    }
}

#[test]
fn a_fallen_figure_draws_no_weapon_in_hand_on_its_back_or_at_its_hips() {
    let profile = AnimProfile::default();
    let loadout = WeaponLoadout {
        main_hand: Some("longsword".to_owned()),
        off_hand: None,
        ranged: Some("longbow".to_owned()),
        focus: None,
        versatile_two_handed: false,
    };
    for anim_state in [AnimState::Death, AnimState::Down, AnimState::Prone] {
        let placements = resolve_loadout_placements(
            &loadout,
            &LoadoutContext {
                stance: LoadoutStance::Melee,
                anim_state,
                active_attack_id: None,
                thrown_released: false,
                profile: &profile,
            },
        );
        assert!(placements.is_empty(), "{anim_state:?}: {placements:?}");
    }
}

/// The shipped mesh `id` resolves to.
fn shipped_mesh(manifest: &WeaponManifest, id: &str) -> df_rig::RigidMesh {
    let resolved = manifest.resolve(id).expect("a shipped weapon");
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/battle/weapons")
        .join(resolved.file);
    df_rig::RigidMesh::from_glb(&std::fs::read(path).expect("the weapon mesh"))
        .expect("the weapon mesh reads")
}

/// The widest `[x, z]` section of `points` (drawn, in the weapon's own frame) whose height
/// along its long axis lies in `band`.
fn section_m(points: &[Vec3], band: std::ops::Range<f32>) -> [f32; 2] {
    let (mut low, mut high) = ([f32::MAX; 2], [f32::MIN; 2]);
    for point in points.iter().filter(|point| band.contains(&point.y)) {
        low = [low[0].min(point.x), low[1].min(point.z)];
        high = [high[0].max(point.x), high[1].max(point.z)];
    }
    [high[0] - low[0], high[1] - low[1]]
}

#[test]
fn a_staff_spear_and_bow_are_drawn_slim_and_a_staff_no_longer_than_its_wielder_is_tall() {
    let manifest = shipped_manifest();
    let drawn = |id: &str, height_m: f32| {
        let resolved = manifest.resolve(id).expect("a shipped weapon");
        let scale = resolved.drawn_scale(height_m);
        let matrix = weapon_matrix(
            SocketFrame {
                origin: Vec3::ZERO,
                rotation: Quat::IDENTITY,
            },
            scale,
            resolved.girth,
            resolved.meta.class,
        );
        let points: Vec<Vec3> = shipped_mesh(&manifest, id)
            .positions
            .iter()
            .map(|&point| matrix.transform_point(Vec3::from_array(point)))
            .collect();
        (points, scale, resolved.meta)
    };
    for height_m in [1.2_f32, 1.55, 1.75, 1.95] {
        let (staff, _, _) = drawn("quarterstaff", height_m);
        let [across, deep] = section_m(&staff, f32::MIN..f32::MAX);
        assert!(
            across.max(deep) <= 0.05,
            "{height_m} m wielder: a {across:.3} x {deep:.3} m staff"
        );
        let long = staff.iter().map(|p| p.y).fold(f32::MIN, f32::max)
            - staff.iter().map(|p| p.y).fold(f32::MAX, f32::min);
        assert!(
            long <= 1.1 * height_m,
            "{height_m} m wielder: a {long:.2} m staff"
        );
        for id in ["spear", "javelin"] {
            let (spear, scale, meta) = drawn(id, height_m);
            let blade = meta.blade_base_m.expect("a spear head")[1] * scale;
            let [across, deep] = section_m(&spear, f32::MIN..blade - 0.02);
            assert!(
                across.max(deep) <= 0.04,
                "{height_m} m wielder: a {across:.3} x {deep:.3} m {id} shaft"
            );
        }
        let (bow, scale, _) = drawn("longbow", height_m);
        // Thin slices, so a limb's curve is not read as its thickness.
        for step in (-30..30).filter(|step: &i32| step.unsigned_abs() >= 8) {
            let from = step as f32 * 0.02 * scale;
            let [across, deep] = section_m(&bow, from..from + 0.02 * scale);
            assert!(
                across.max(deep) <= 0.04,
                "{height_m} m wielder: a {across:.3} x {deep:.3} m bow limb at {from:.2} m"
            );
        }
    }
}

#[test]
fn a_weapon_in_hand_swings_just_clear_of_the_head_and_two_hands_must_meet_to_share_it() {
    // A blade held at the shoulder pointing straight through the head turns aside just enough.
    let grip = SocketFrame {
        origin: Vec3::new(0.25, 1.45, 0.0),
        rotation: Quat::from_axis_angle(Vec3::new(0.0, 0.0, 1.0), 60.0_f32.to_radians()),
    };
    let head = Vec3::new(0.0, 1.6, 0.0);
    let tip = Vec3::new(0.0, 1.0, 0.0);
    let cleared = swing_clear(grip, tip, 1.0, head, 0.13);
    let along = cleared.rotation.rotate(Vec3::UP);
    let to_head = head - cleared.origin;
    let nearest = (to_head - along * to_head.dot(along)).length();
    assert!(
        (nearest - 0.13).abs() < 2e-3,
        "passes {nearest} m from the head"
    );
    // One already clear is untouched.
    let clear = swing_clear(grip, tip, 1.0, Vec3::new(0.0, 1.6, 1.0), 0.13);
    assert_eq!(clear, grip);
    // Palms 0.2 m apart share a greatsword's 0.18 m grip; a free swinging hand does not.
    let right = Vec3::new(0.2, 1.1, 0.3);
    assert!(hands_share_grip(
        right,
        Vec3::new(0.05, 1.0, 0.25),
        -0.18,
        1.0
    ));
    assert!(!hands_share_grip(
        right,
        Vec3::new(-0.3, 1.0, -0.1),
        -0.18,
        1.0
    ));
    // The off hand never reaches for a grip behind the chest.
    let chest = Vec3::new(0.0, 1.3, 0.0);
    let forward = Vec3::new(0.0, 0.0, 1.0);
    assert!(offhand_target_in_front(
        Vec3::new(0.1, 1.1, 0.3),
        chest,
        forward
    ));
    assert!(!offhand_target_in_front(
        Vec3::new(0.1, 1.1, -0.3),
        chest,
        forward
    ));
}

/// A rig the audits pose: every party rig on disk and the uploaded heroes kept in the scratch
/// folder (the live Captain plays Maren's rig, the live Silvain `charged_slash-242`).
struct AuditRig {
    name: String,
    model: df_rig::RiggedModel,
    profile: df_rig::RigProfile,
    footing: crate::animator::Footing,
    height_m: f32,
}

fn models_folder() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/battle/models")
}

fn models_manifest() -> crate::models::ModelManifest {
    serde_json::from_slice(&std::fs::read(models_folder().join("manifest.json")).expect("manifest"))
        .expect("the models manifest")
}

fn audit_rigs() -> Vec<AuditRig> {
    use df_rig::{Conventions, RigProfile, RiggedModel};
    let manifest = models_manifest();
    let conventions = Conventions::from_json(
        &std::fs::read(models_folder().join(&manifest.skeletons)).expect("skeletons"),
    )
    .expect("the conventions");
    let mixamo = conventions.get("mixamo").expect("mixamo");
    let party = manifest.characters.iter().map(|(name, entry)| {
        (
            name.clone(),
            models_folder().join(&entry.model),
            conventions.get(&entry.convention).expect("convention"),
            entry.height_m().expect("a species height"),
        )
    });
    // The GLBs scratch/upload_dev_models.py uploads to the live levels, drawn as the live
    // custom-model path draws them: the mixamo convention, at the unit's species height when it
    // has one (the heroes) or else at the Medium size's (custom_model_height_m).
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let uploaded = [
        (
            "hero-6",
            "scratch/alpha154-clips/charged_slash-242.glb",
            Some(1.75),
        ),
        (
            "hero-9",
            "scratch/alpha154-samples/bram-z-rigged.glb",
            Some(1.95),
        ),
        (
            "scout_1",
            "assets/battle/models/maren/maren-rigged.glb",
            None,
        ),
        (
            "bandit_2",
            "assets/battle/models/kaelen/kaelen-rigged.glb",
            None,
        ),
        (
            "bandit_3",
            "assets/battle/models/bram/bram-rigged.glb",
            None,
        ),
        (
            "bandit_4",
            "assets/battle/models/lyra/lyra-rigged.glb",
            None,
        ),
    ]
    .map(|(name, file, height_m)| (name.to_owned(), repo.join(file), mixamo, height_m));
    party
        .map(|(name, path, convention, height_m)| (name, path, convention, Some(height_m)))
        .chain(uploaded)
        .filter_map(|(name, path, convention, height_m)| {
            let model = RiggedModel::from_glb(&std::fs::read(path).ok()?).expect("the model");
            let profile = RigProfile::new(&model.rig, convention).expect("the profile");
            let footing = crate::animator::footing(&model, &profile);
            let height_m = height_m.unwrap_or_else(|| {
                let medium = crate::wire::CreatureSize::Medium;
                crate::models::custom_model_height_m(
                    None,
                    medium,
                    crate::figures::heights().size_m(medium),
                    footing.height,
                )
            });
            Some(AuditRig {
                name,
                model,
                profile,
                footing,
                height_m,
            })
        })
        .collect()
}

fn audit_clip(name: &str) -> df_rig::StandardClip {
    let manifest = models_manifest();
    df_rig::StandardClip::from_json(
        &std::fs::read(models_folder().join(&manifest.clips[name].file)).expect("the clip"),
    )
    .expect("the clip reads")
}

/// One rig posed in a clip, facing +Z on the origin.
struct PosedJoints {
    placed: df_rig::Mat4,
    locals: Vec<df_rig::Transform>,
    worlds: Vec<df_rig::Mat4>,
}

struct Posed {
    joints: PosedJoints,
    /// The highest point of its skinned mesh.
    crown_y: f32,
    /// Level, from its right shoulder to its left (with straight up, the plane its chest faces).
    across: Vec3,
    /// The box around its skinned mesh seen square on to its chest, m².
    body_box_m2: f32,
}

// Position-only audits need the original skeleton but never query the
// silhouette. Do not skin an entire mesh for each hand on every frame.
fn pose_joints(rig: &AuditRig, clip: &df_rig::StandardClip, fraction: f32) -> PosedJoints {
    let scale = rig.height_m / rig.footing.height;
    let placed = crate::animator::figure_matrix([0.0; 3], 0.0, scale, &rig.footing, 0.0);
    let (mut locals, mut worlds) = (Vec::new(), Vec::new());
    rig.profile.pose_locals(
        &rig.model.rig,
        &clip.sample(fraction * clip.duration_s(), true),
        &mut locals,
    );
    rig.model.rig.world_matrices(&locals, &mut worlds);
    PosedJoints {
        placed,
        locals,
        worlds,
    }
}

fn pose(rig: &AuditRig, clip: &df_rig::StandardClip, fraction: f32) -> Posed {
    use df_rig::{Mat4, StandardBone};
    let PosedJoints {
        placed,
        locals,
        worlds,
    } = pose_joints(rig, clip, fraction);
    let mut joints = Vec::new();
    let joint = |bone: StandardBone| {
        placed.transform_point(worlds[rig.profile.node(bone).expect("a joint")].translation())
    };
    let shoulders = joint(StandardBone::LeftUpperArm) - joint(StandardBone::RightUpperArm);
    let across = Vec3::new(shoulders.x, 0.0, shoulders.z)
        .normalized()
        .expect("level shoulders");
    rig.model.skin.joint_matrices(&worlds, &mut joints);
    let (mut low, mut high, mut crown_y) = ([f32::MAX; 2], [f32::MIN; 2], f32::MIN);
    let mesh = &rig.model.mesh;
    for ((position, slots), weights) in mesh.positions.iter().zip(&mesh.joints).zip(&mesh.weights) {
        let point = Vec3::from_array(*position);
        let mut skinned = Vec3::ZERO;
        for (slot, weight) in slots.iter().zip(weights) {
            skinned = skinned + Mat4(joints[usize::from(*slot)]).transform_point(point) * *weight;
        }
        let drawn = placed.transform_point(skinned);
        crown_y = crown_y.max(drawn.y);
        let seen = [drawn.dot(across), drawn.y];
        low = [low[0].min(seen[0]), low[1].min(seen[1])];
        high = [high[0].max(seen[0]), high[1].max(seen[1])];
    }
    Posed {
        joints: PosedJoints {
            placed,
            locals,
            worlds,
        },
        crown_y,
        across,
        body_box_m2: (high[0] - low[0]) * (high[1] - low[1]),
    }
}

/// One weapon drawn on a posed wielder, as the stage draws it.
struct Drawn {
    placement: crate::weapons::WeaponPlacement,
    frame: SocketFrame,
    scale: f32,
}

/// What `loadout` draws on `rig` posed in `posed` in `state`, the stage's way: placements, the
/// off hand's IK onto a two-handed grip, each frame settled on the body. Also the wielder's body
/// and its left palm after the IK.
fn draw_loadout(
    rig: &AuditRig,
    posed: &PosedJoints,
    loadout: &WeaponLoadout,
    profile: &AnimProfile,
    state: AnimState,
) -> (Vec<Drawn>, crate::weapons::WielderBody, Vec3) {
    use crate::weapons::{
        WielderBody, body_clear_frame, held_weapon_frame, offhand_grip, stands_on_guard,
        two_hand_hold, weapon_hand_pull,
    };
    use df_rig::{ArmSide, BowAimInput, IkBackend, IkPose, TwoBoneIkConfig, solve_bow_aim};
    // The IK the stage runs: the default backend behind `df_rig`'s port.
    let ik = IkBackend::default().solver();
    let manifest = shipped_manifest();
    let placements = resolve_loadout_placements(
        loadout,
        &LoadoutContext {
            stance: LoadoutStance::initial_for(profile, loadout),
            anim_state: state,
            active_attack_id: None,
            thrown_released: false,
            profile,
        },
    );
    let (mut locals, mut worlds) = (posed.locals.clone(), posed.worlds.clone());
    let placed = posed.placed;
    let figure_rot = placed.rotation_quat();
    let before = rig.profile.socket_frames(&worlds, &placed, figure_rot);
    let anchors = crate::animator::body_anchors(&rig.profile, &worlds, &placed).expect("the body");
    let forward = Vec3::new(0.0, 0.0, 1.0);
    let body = WielderBody::new(
        &anchors,
        &before,
        rig.height_m,
        forward,
        stands_on_guard(state).then_some(Vec3::ZERO),
    )
    .expect("hips");
    // As `ModelStage` does: the off hand onto the grip, the weapon hand brought in first when
    // the off hand can take none from where the clip holds it, the weapon drawn as that hold.
    let mut two_handed_hold = None;
    if let Some(primary) = placements
        .iter()
        .find(|p| p.is_primary_active && p.mode == WeaponUseMode::TwoHanded)
        && let Some(resolved) = manifest.resolve(&primary.weapon_id)
        && let (Some(mut right), Some(left)) = (
            before[WeaponSocket::RightHand.index()],
            before[WeaponSocket::LeftHand.index()],
        )
    {
        let meta = &resolved.meta;
        let scale = resolved.drawn_scale(rig.height_m);
        let mut hold = two_hand_hold(right, left, meta, scale, resolved.girth, &body);
        if hold.is_none()
            && let Some(pull) = weapon_hand_pull(right, left, meta, scale, resolved.girth, &body)
        {
            let _ = ik.solve_arm(
                &mut IkPose {
                    rig: &rig.model.rig,
                    profile: &rig.profile,
                    locals: &mut locals,
                    worlds: &mut worlds,
                    placed,
                },
                pull,
                TwoBoneIkConfig {
                    side: ArmSide::Right,
                    deadzone_m: 0.0,
                    full_blend_m: 0.0,
                    ..TwoBoneIkConfig::default()
                },
            );
            right = rig
                .profile
                .socket_frame(WeaponSocket::RightHand, &worlds, &placed, figure_rot)
                .expect("a right hand");
            hold = two_hand_hold(right, left, meta, scale, resolved.girth, &body);
        }
        if let (Some(hold), Some(secondary)) = (hold, meta.secondary_grip_m) {
            let _ = ik.solve_arm(
                &mut IkPose {
                    rig: &rig.model.rig,
                    profile: &rig.profile,
                    locals: &mut locals,
                    worlds: &mut worlds,
                    placed,
                },
                offhand_grip(hold, secondary, scale),
                TwoBoneIkConfig {
                    deadzone_m: 0.0,
                    full_blend_m: 0.0,
                    ..TwoBoneIkConfig::default()
                },
            );
            two_handed_hold = Some(hold);
        }
    }
    let sockets = rig.profile.socket_frames(&worlds, &placed, figure_rot);
    let room = crate::weapons::SlingRoom {
        crown_y: crate::weapons::posed_crown_y(
            Vec3::from_array(anchors.head),
            Vec3::from_array(anchors.chest),
            rig.footing.crown * rig.height_m / rig.footing.height,
        ),
        floor_y: 0.0,
        forward,
    };
    let mut drawn = Vec::new();
    for placement in placements {
        let resolved = manifest.resolve(&placement.weapon_id).expect("a weapon");
        let meta = &resolved.meta;
        let scale = resolved.drawn_scale(rig.height_m);
        let hold = two_handed_hold
            .filter(|_| placement.mode == WeaponUseMode::TwoHanded && placement.is_primary_active);
        let frame = if let Some(hold) = hold {
            hold
        } else if placement.mode == WeaponUseMode::Bow {
            let left = sockets[WeaponSocket::LeftHand.index()].expect("a left hand");
            solve_bow_aim(&BowAimInput {
                left_hand: left,
                right_hand: sockets[WeaponSocket::RightHand.index()].unwrap_or(left),
                aim_target_world: None,
                fallback_aim_direction: forward,
                aim_blend: 0.0,
                is_drawing: false,
                bowstring_top_local: Vec3::from_array(meta.bowstring_top_m.expect("a string")),
                bowstring_bottom_local: Vec3::from_array(
                    meta.bowstring_bottom_m.expect("a string"),
                ),
                arrow_rest_local: Vec3::from_array(meta.tip_offset_m),
                weapon_scale: scale,
            })
            .bow_frame
        } else {
            let Some(frame) = held_weapon_frame(
                placement.mode,
                placement.socket,
                &sockets,
                meta,
                scale,
                &room,
            ) else {
                continue;
            };
            frame
        };
        let frame = if hold.is_some() {
            frame
        } else {
            body_clear_frame(
                frame,
                placement.mode,
                placement.socket,
                meta,
                scale,
                resolved.girth,
                &body,
            )
        };
        drawn.push(Drawn {
            placement,
            frame,
            scale,
        });
    }
    let left_palm = sockets[WeaponSocket::LeftHand.index()]
        .expect("a left hand")
        .origin;
    (drawn, body, left_palm)
}

/// The area of the box around `points` seen square on to a chest facing across `across`
/// (level, unit), along the drawn weapon's own long axis `along` and the axis across it.
fn seen_box_m2(points: &[Vec3], along: Vec3, across: Vec3) -> f32 {
    let seen = |point: Vec3| [point.dot(across), point.y];
    let [x, y] = seen(along);
    let length = x.hypot(y).max(1e-6);
    let (along, normal) = ([x / length, y / length], [-y / length, x / length]);
    let span = |axis: [f32; 2]| {
        let (low, high) = points
            .iter()
            .fold((f32::MAX, f32::MIN), |(low, high), &point| {
                let [x, y] = seen(point);
                let at = x * axis[0] + y * axis[1];
                (low.min(at), high.max(at))
            });
        high - low
    };
    span(along) * span(normal)
}

/// The area the triangles `indices` of `points` cover seen square on to a chest facing across
/// `across`: the weapon's projected silhouette, on a 5 mm grid.
fn silhouette_m2(points: &[Vec3], indices: &[u32], across: Vec3) -> f32 {
    const CELL_M: f32 = 0.005;
    let seen: Vec<[f32; 2]> = points
        .iter()
        .map(|point| [point.dot(across) / CELL_M, point.y / CELL_M])
        .collect();
    let mut cells = std::collections::BTreeSet::new();
    for triangle in indices.as_chunks::<3>().0 {
        let [a, b, c] = triangle.map(|index| seen[index as usize]);
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
        if area.abs() < 1e-9 {
            continue;
        }
        let low = [a[0].min(b[0]).min(c[0]), a[1].min(b[1]).min(c[1])];
        let high = [a[0].max(b[0]).max(c[0]), a[1].max(b[1]).max(c[1])];
        for x in low[0].floor() as i32..=high[0].ceil() as i32 {
            for y in low[1].floor() as i32..=high[1].ceil() as i32 {
                let p = [x as f32 + 0.5, y as f32 + 0.5];
                let edge = |u: [f32; 2], v: [f32; 2]| {
                    ((v[0] - u[0]) * (p[1] - u[1]) - (p[0] - u[0]) * (v[1] - u[1])) * area.signum()
                };
                if edge(a, b) >= 0.0 && edge(b, c) >= 0.0 && edge(c, a) >= 0.0 {
                    cells.insert((x, y));
                }
            }
        }
    }
    cells.len() as f32 * CELL_M * CELL_M
}

/// The median over 1 cm slices along `long` (an axis index) of each slice's thinner side: how
/// thick the weapon's body is, its hilt or guard aside.
fn body_thickness_m(points: &[[f32; 3]], long: usize) -> f32 {
    let sides: Vec<usize> = (0..3).filter(|&axis| axis != long).collect();
    let mut slices: BTreeMap<i32, ([f32; 2], [f32; 2])> = BTreeMap::new();
    for point in points {
        let slice = slices
            .entry((point[long] / 0.01).floor() as i32)
            .or_insert(([f32::MAX; 2], [f32::MIN; 2]));
        for (index, &axis) in sides.iter().enumerate() {
            slice.0[index] = slice.0[index].min(point[axis]);
            slice.1[index] = slice.1[index].max(point[axis]);
        }
    }
    let mut thin: Vec<f32> = slices
        .values()
        .map(|(low, high)| (high[0] - low[0]).min(high[1] - low[1]))
        .collect();
    thin.sort_by(f32::total_cmp);
    thin.get(thin.len() / 2).copied().unwrap_or(0.0)
}

/// How far `grip` sits outside `capsule` (with a weapon's half thickness), negative inside.
fn grip_gap_m(grip: Vec3, capsule: &crate::weapons::BodyCapsule) -> f32 {
    let span = capsule.to - capsule.from;
    let along = (grip - capsule.from).dot(span) / span.dot(span).max(1e-9);
    let nearest = capsule.from + span * along.clamp(0.0, 1.0);
    (grip - nearest).length() - capsule.radius - crate::weapons::WEAPON_HALF_THICKNESS_M
}

fn audit_loadout(
    main: Option<&str>,
    off: Option<&str>,
    ranged: Option<&str>,
    focus: Option<&str>,
) -> WeaponLoadout {
    WeaponLoadout {
        main_hand: main.map(str::to_owned),
        off_hand: off.map(str::to_owned),
        ranged: ranged.map(str::to_owned),
        focus: focus.map(str::to_owned),
        versatile_two_handed: false,
    }
}

/// Every state the audits pose, the clip it plays and when.
const AUDIT_POSES: [(AnimState, &str, &[f32]); 7] = [
    (AnimState::Idle, "combat_idle", &[0.0, 0.5]),
    (AnimState::Melee, "attack", &[0.2, 0.37, 0.6]),
    (AnimState::Ranged, "archery_shot", &[0.3, 0.6]),
    (AnimState::Dodge, "stand_dodge", &[0.25, 0.5]),
    (AnimState::Cast, "arcane_bolt", &[0.3, 0.6]),
    (AnimState::Walk, "walk", &[0.25]),
    (AnimState::Run, "run", &[0.5]),
];

#[test]
fn sling_clearance_follows_the_shoulders_in_a_deep_bend() {
    let manifest = shipped_manifest();
    for size in [0.65, 1., 1.65] {
        for pitch in [0.0_f32, 0.65, 1.2, 1.48] {
            let mut back = back_center(Vec3::new(0., 1.25, -0.15) * size);
            let bend = Quat::from_axis_angle(Vec3::new(1., 0., 0.), pitch);
            back.rotation = bend * back.rotation;
            let outward = bend.rotate(Vec3::new(0., 0., -1.));
            let room = SlingRoom {
                crown_y: 1.8 * size,
                floor_y: 0.,
                forward: Vec3::new(0., 0., 1.),
            };
            for id in [
                "shortbow",
                "longbow",
                "light_crossbow",
                "halberd",
                "greatsword",
            ] {
                let prop = manifest.resolve(id).unwrap();
                let frame = back_stow_frame(
                    back,
                    WeaponSocket::BackCenter,
                    false,
                    &prop.meta,
                    prop.length_scale * size,
                    &room,
                );
                let normal = crate::weapons::sling_normal(frame, prop.meta.class);
                assert!(normal.dot(outward) > 0.9999, "{size} {pitch} {id}");
                if pitch >= 1.2 && prop.meta.class == WeaponClass::Bow {
                    assert!(
                        (frame.origin - back.origin).dot(outward) >= -0.002,
                        "sling sinks into the shoulders at {size} {pitch} {id}"
                    );
                }
            }
        }
    }
}

#[test]
fn the_sling_clears_a_large_torso_through_a_deep_turn() {
    let rigs = audit_rigs();
    let rig = rigs.iter().find(|r| r.name == "ogre").unwrap();
    let clip = audit_clip("attack");
    let manifest = shipped_manifest();
    let loadout = audit_loadout(Some("spear"), None, Some("javelin"), None);
    for i in 0..=30 {
        let posed = pose_joints(rig, &clip, i as f32 / 30.);
        let (drawn, body, _) = draw_loadout(
            rig,
            &posed,
            &loadout,
            &AnimProfile::default(),
            AnimState::Melee,
        );
        let item = drawn
            .iter()
            .find(|prop| prop.placement.weapon_id == "javelin")
            .unwrap();
        let prop = manifest.resolve(&item.placement.weapon_id).unwrap();
        for capsule in &body.capsules {
            let gap = crate::weapons::weapon_body_gap(item.frame, &prop.meta, item.scale, capsule);
            assert!(gap >= -0.001, "sample {i} gap {gap}");
        }
    }
}

#[test]
fn no_weapon_passes_through_its_wielder_or_sticks_up_and_every_stowed_weapon_is_slim() {
    use crate::weapons::{GUARD_REACH_M, weapon_body_gap};
    let manifest = shipped_manifest();
    let caster = AnimProfile {
        anim_style: Some("arcane_caster".to_owned()),
        ..AnimProfile::default()
    };
    let fighter = AnimProfile::default();
    let lyra = WeaponLoadout {
        versatile_two_handed: true,
        ..audit_loadout(
            Some("quarterstaff"),
            None,
            Some("dagger"),
            Some("arcane_focus_wand"),
        )
    };
    let loadouts = [
        (
            "longsword+shield, longbow",
            audit_loadout(Some("longsword"), Some("shield"), Some("longbow"), None),
            &fighter,
        ),
        (
            "greatsword, light crossbow",
            audit_loadout(Some("greatsword"), None, Some("light_crossbow"), None),
            &fighter,
        ),
        ("quarterstaff, dagger, wand", lyra, &caster),
        (
            "spear, javelin",
            audit_loadout(Some("spear"), None, Some("javelin"), None),
            &fighter,
        ),
        (
            "greataxe, handaxe",
            audit_loadout(Some("greataxe"), None, Some("handaxe"), None),
            &fighter,
        ),
        (
            "shortsword, longbow",
            audit_loadout(Some("shortsword"), None, Some("longbow"), None),
            &fighter,
        ),
        (
            "rapier+dagger, shortbow",
            audit_loadout(Some("rapier"), Some("dagger"), Some("shortbow"), None),
            &fighter,
        ),
        (
            "halberd",
            audit_loadout(Some("halberd"), None, None, None),
            &fighter,
        ),
        (
            "scimitar, light crossbow",
            audit_loadout(Some("scimitar"), None, Some("light_crossbow"), None),
            &fighter,
        ),
    ];
    let mut table = vec![format!(
        "{:<8} {:<16} {:<26} {:<16} {:<17} {:>6} {:>6} {:>5} {:>6} {:>6} {:>5} {:>5} {:>6}",
        "rig",
        "clip@t",
        "loadout",
        "weapon",
        "mode",
        "gap m",
        "len m",
        "thin",
        "top+",
        "reach",
        "sil%",
        "obb%",
        "2h m"
    )];
    let mut failures = Vec::new();
    let mut meshes = BTreeMap::new();
    let rigs = audit_rigs();
    for rig in &rigs {
        println!(
            "audited rig {:<9} drawn {:.2} m tall",
            rig.name, rig.height_m
        );
    }
    for (state, clip_name, fractions) in AUDIT_POSES {
        let clip = audit_clip(clip_name);
        for rig in &rigs {
            for &fraction in fractions {
                let posed = pose(rig, &clip, fraction);
                let at = format!("{clip_name}@{fraction}");
                for (label, loadout, profile) in &loadouts {
                    let (drawn, body, left_palm) =
                        draw_loadout(rig, &posed.joints, loadout, profile, state);
                    for Drawn {
                        placement,
                        frame,
                        scale,
                    } in drawn
                    {
                        let resolved = manifest.resolve(&placement.weapon_id).expect("a weapon");
                        let meta = &resolved.meta;
                        let id = &placement.weapon_id;
                        let mode = placement.mode;
                        let in_hand = matches!(
                            mode,
                            WeaponUseMode::OneHanded
                                | WeaponUseMode::TwoHanded
                                | WeaponUseMode::Bow
                        );
                        let on_back = matches!(
                            placement.socket,
                            WeaponSocket::BackDiagonal | WeaponSocket::BackCenter
                        ) && !in_hand;
                        // A grip inside a capsule (a hand on the hip) leaves that capsule to
                        // the clip, as `clear_of_body` does; so does a shield worn on the arm.
                        let gap = body
                            .capsules
                            .iter()
                            .filter(|capsule| {
                                mode != WeaponUseMode::Shield
                                    && grip_gap_m(frame.origin, capsule) > 0.0
                            })
                            .map(|capsule| weapon_body_gap(frame, meta, scale, capsule))
                            .fold(f32::MAX, f32::min);
                        let mesh = meshes
                            .entry(resolved.mesh_id.to_owned())
                            .or_insert_with(|| shipped_mesh(&manifest, id));
                        let matrix = weapon_matrix(frame, scale, resolved.girth, meta.class);
                        let local = weapon_matrix(
                            SocketFrame {
                                origin: Vec3::ZERO,
                                rotation: Quat::IDENTITY,
                            },
                            scale,
                            resolved.girth,
                            meta.class,
                        );
                        let long = if meta.class == WeaponClass::Crossbow {
                            2
                        } else {
                            1
                        };
                        let mut long_axis = Vec3::ZERO.to_array();
                        long_axis[long] = 1.0;
                        let points: Vec<[f32; 3]> = mesh
                            .positions
                            .iter()
                            .map(|point| local.transform_point(Vec3::from_array(*point)).to_array())
                            .collect();
                        let (low, high) =
                            points.iter().fold((f32::MAX, f32::MIN), |(low, high), p| {
                                (low.min(p[long]), high.max(p[long]))
                            });
                        let (length_m, thin_m) = (high - low, body_thickness_m(&points, long));
                        let world: Vec<Vec3> = mesh
                            .positions
                            .iter()
                            .map(|point| matrix.transform_point(Vec3::from_array(*point)))
                            .collect();
                        let (bottom, top) =
                            world.iter().fold((f32::MAX, f32::MIN), |(low, high), p| {
                                (low.min(p.y), high.max(p.y))
                            });
                        let over_crown = top - posed.crown_y;
                        let sil =
                            silhouette_m2(&world, &mesh.indices, posed.across) / posed.body_box_m2;
                        let obb = seen_box_m2(
                            &world,
                            matrix.transform_vector(Vec3::from_array(long_axis)),
                            posed.across,
                        ) / posed.body_box_m2;
                        let tip = matrix.transform_point(Vec3::from_array(meta.tip_offset_m));
                        let reach = tip.x.hypot(tip.z);
                        let two_hand = (mode == WeaponUseMode::TwoHanded
                            && placement.is_primary_active
                            && meta.class != WeaponClass::Crossbow)
                            .then(|| {
                                let grip = frame.origin
                                    + frame.rotation.rotate(Vec3::UP)
                                        * (meta.secondary_grip_m.expect("a grip") * scale);
                                (grip - left_palm).length()
                            });
                        table.push(format!(
                            "{:<8} {:<16} {:<26} {:<16} {:<17} {:>6.3} {:>6.2} {:>5.3} {:>+6.2} \
                             {:>6.2} {:>4.0}% {:>4.0}% {:>6}",
                            rig.name,
                            at,
                            label,
                            id,
                            format!("{mode:?}"),
                            if gap == f32::MAX { f32::NAN } else { gap },
                            length_m,
                            thin_m,
                            over_crown,
                            reach,
                            sil * 100.0,
                            obb * 100.0,
                            two_hand.map_or("-".to_owned(), |gap| format!("{gap:.3}")),
                        ));
                        let what = format!("{} {at} {label}: {id} {mode:?}", rig.name);
                        if gap < -0.005 {
                            failures.push(format!("{what} {gap:.3} m into the body"));
                        }
                        if let Some(off) = two_hand
                            && off > 0.05
                        {
                            failures.push(format!("{what} off hand {off:.3} m from its grip"));
                        }
                        let grown = df_rig::wielder_weapon_scale(rig.height_m).max(1.);
                        if matches!(mode, WeaponUseMode::OneHanded | WeaponUseMode::TwoHanded)
                            && body.on_guard_at.is_some()
                            // The reference footprint is a Medium square. Larger
                            // models and props share the rig's world-space scale.
                            && reach > GUARD_REACH_M * grown + 0.01
                        {
                            failures.push(format!("{what} on guard reaches {reach:.2} m"));
                        }
                        // Standing up, a slung bow hangs along the spine (rubric A-2).
                        let standing = matches!(clip_name, "combat_idle" | "walk" | "run");
                        let spine = (body.capsules[1].to - body.capsules[1].from)
                            .normalized()
                            .expect("a spine");
                        let tilt = frame
                            .rotation
                            .rotate(Vec3::UP)
                            .dot(spine)
                            .abs()
                            .acos()
                            .to_degrees();
                        // A Small wielder's longbow (a Heavy weapon taller than it) cannot
                        // hang within 35 deg and under its crown: it leans the least that
                        // fits (<= 45).
                        let most_tilt = if rig.height_m >= 1.4 { 35.0 } else { 45.0 };
                        if on_back && meta.class == WeaponClass::Bow && standing && tilt > most_tilt
                        {
                            failures.push(format!("{what} slung {tilt:.0} deg off the spine"));
                        }
                        if on_back && (over_crown > 0.155 || bottom < 0.05) {
                            failures.push(format!(
                                "{what} slung {bottom:.2} m up to {over_crown:+.2} m over the crown"
                            ));
                        }
                        if !in_hand && meta.class != WeaponClass::Shield {
                            // The rubric's sizes are for a Medium wielder; a weapon scales
                            // with its wielder (`df_rig::wielder_weapon_scale`).
                            let srd_m = srd_weapon_spec(id).map_or(0.0, |spec| spec.length_m);
                            if length_m > 1.25_f32.max(srd_m) * grown + 0.01
                                || thin_m > 0.06 * grown
                                || sil > 0.30
                            {
                                failures.push(format!(
                                    "{what} stowed: {length_m:.2} m long, {thin_m:.3} m \
                                     thick, {:.0}% of the body",
                                    sil * 100.0
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    println!("{}", table.join("\n"));
    assert!(table.len() > 1000, "the party is on disk");
    assert!(
        failures.is_empty(),
        "{} failures: {failures:#?}",
        failures.len()
    );
}

#[test]
fn lyra_holds_her_quarterstaff_in_both_hands_in_every_standing_pose() {
    let caster = AnimProfile {
        anim_style: Some("arcane_caster".to_owned()),
        ..AnimProfile::default()
    };
    let loadout = WeaponLoadout {
        versatile_two_handed: true,
        ..audit_loadout(
            Some("quarterstaff"),
            None,
            Some("dagger"),
            Some("arcane_focus_wand"),
        )
    };
    let rig = audit_rigs()
        .into_iter()
        .find(|rig| rig.name == "lyra")
        .expect("Lyra's rig");
    let grip_m = shipped_manifest()
        .resolve("quarterstaff")
        .expect("a quarterstaff")
        .meta
        .secondary_grip_m
        .expect("an off-hand grip");
    // Survivors stand in their idle through the victory shot, so it is the victory pose too.
    for (state, clip_name, fractions) in [
        (AnimState::Idle, "combat_idle", &[0.0, 0.25, 0.5, 0.75][..]),
        (AnimState::Dodge, "stand_dodge", &[0.25, 0.5, 0.75]),
        (AnimState::Cast, "arcane_bolt", &[0.3, 0.6]),
        (AnimState::Melee, "attack", &[0.2, 0.37, 0.6]),
        (AnimState::Walk, "walk", &[0.25, 0.75]),
        (AnimState::Run, "run", &[0.25, 0.5]),
    ] {
        let clip = audit_clip(clip_name);
        for &fraction in fractions {
            let posed = pose_joints(&rig, &clip, fraction);
            let (drawn, body, left_palm) = draw_loadout(&rig, &posed, &loadout, &caster, state);
            let staff = drawn
                .iter()
                .find(|drawn| drawn.placement.weapon_id == "quarterstaff")
                .expect("the staff");
            assert_eq!(
                staff.placement.mode,
                WeaponUseMode::TwoHanded,
                "{clip_name}@{fraction}: the staff in both hands"
            );
            let grip = crate::weapons::offhand_grip(staff.frame, grip_m, staff.scale);
            let gap = (grip - left_palm).length();
            assert!(
                gap <= 0.05,
                "{clip_name}@{fraction}: left hand {gap:.3} m from the staff's grip"
            );
            assert!(
                offhand_target_in_front(grip, body.chest, body.forward),
                "{clip_name}@{fraction}: the grip behind the chest"
            );
        }
    }
}

/// An idle loops for minutes, so a weapon that snaps between neighbouring idle frames (a
/// discrete grip search, `GRIP_DIRECTIONS` or `PULL_STEPS`, flipping its pick) is seen as a
/// constant twitch: across every frame of each style's idle, wrap included, every drawn weapon
/// turns at most 3 degrees and moves at most a centimetre a frame.
///
/// An audit, run with `--ignored`: the continuous refinements (pull and searched grip bisected to
/// the edge, the shaft re-rolled to the hands' edge after settling, `swing_clear` growing from
/// nothing) leave the switches between the hold's branches (the clip's chord, the guard's aim,
/// the searched grip; pulled or not), which are discrete by design and need the hold policy
/// itself made continuous (or smoothed across frames by the stage) before this can gate.
#[test]
#[ignore = "audit: two-hand hold branch switches still snap (see the doc comment)"]
fn a_weapon_held_through_an_idle_never_jitters() {
    const MOST_TURN_DEG: f32 = 3.0;
    const MOST_SHIFT_M: f32 = 0.01;
    let knight = AnimProfile {
        anim_style: Some("heavy_knight".to_owned()),
        ..AnimProfile::default()
    };
    let fighter = AnimProfile::default();
    let staff = WeaponLoadout {
        versatile_two_handed: true,
        ..audit_loadout(Some("quarterstaff"), None, None, None)
    };
    let loadouts = [
        (
            "greatsword",
            audit_loadout(Some("greatsword"), None, None, None),
        ),
        (
            "greataxe",
            audit_loadout(Some("greataxe"), None, None, None),
        ),
        ("halberd", audit_loadout(Some("halberd"), None, None, None)),
        ("quarterstaff", staff),
        (
            "longsword+shield",
            audit_loadout(Some("longsword"), Some("shield"), None, None),
        ),
    ];
    let manifest = models_manifest();
    let rigs = audit_rigs();
    let mut failures = Vec::new();
    for profile in [&knight, &fighter] {
        let Some(crate::models::Resolved {
            motion: crate::models::Motion::Clip(clip_name),
            ..
        }) = manifest.resolve_for(profile, AnimState::Idle, 0)
        else {
            panic!("{profile:?} idles on a clip");
        };
        let clip = audit_clip(&clip_name);
        let frames = (clip.duration_s() / clip.frame_s()).round() as usize;
        for rig in rigs
            .iter()
            .filter(|rig| manifest.characters.contains_key(&rig.name))
        {
            for (label, loadout) in &loadouts {
                let drawn_at = |frame: usize| {
                    let posed = pose_joints(rig, &clip, frame as f32 / frames as f32);
                    draw_loadout(rig, &posed, loadout, profile, AnimState::Idle).0
                };
                let mut last = drawn_at(0);
                for frame in 1..=frames {
                    let next = drawn_at(frame);
                    for (before, after) in last.iter().zip(&next) {
                        let turn = before
                            .frame
                            .rotation
                            .angle_to(after.frame.rotation)
                            .to_degrees();
                        let shift = (before.frame.origin - after.frame.origin).length();
                        if turn > MOST_TURN_DEG || shift > MOST_SHIFT_M {
                            failures.push(format!(
                                "{} {clip_name} f{frame} {label} {}: turns {turn:.2} deg, \
                                 moves {:.1} mm",
                                rig.name,
                                after.placement.weapon_id,
                                shift * 1000.0
                            ));
                        }
                    }
                    last = next;
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "idle weapons jitter:\n{}",
        failures.join("\n")
    );
}
