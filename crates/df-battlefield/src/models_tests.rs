use crate::models::{
    AnimProfile, AnimState, AnimStyle, ModelManifest, ModelManifestError, Motion, Procedural,
    SpeciesLocomotion, SrdClass, SrdSpecies, StateEntry,
};
use crate::wire::CombatantVisual;

/// A manifest whose `states` table is `states` (a JSON object body).
fn manifest(states: &str) -> ModelManifest {
    serde_json::from_str(&format!(
        r#"{{
            "skeletons": "skeletons.json",
            "characters": {{
                "maren": {{ "model": "maren/maren-rigged.glb", "species": "tiefling",
                            "size": "medium",
                            "convention": "mixamo", "source": "test" }}
            }},
            "clips": {{ "walk": {{ "file": "clips/walk.clip.json", "source": "test" }} }},
            "states": {{ {states} }},
            "locomotion": {{ "run_from_squares": 3, "square_ms": [450, 900] }},
            "art": {{ "maren": "maren" }}
        }}"#
    ))
    .expect("the test manifest parses")
}

/// Every state but the ones `states` sets, falling back to idle.
fn whole(states: &str) -> String {
    let mut table = String::from(states);
    for state in AnimState::ALL {
        if !states.contains(&format!("\"{}\"", state.key())) {
            table.push_str(&format!(r#", "{}": {{ "fallback": "idle" }}"#, state.key()));
        }
    }
    table
}

#[test]
fn every_state_has_a_key_that_reads_back() {
    for state in AnimState::ALL {
        assert_eq!(AnimState::from_key(state.key()), Some(state));
    }
}

#[test]
fn a_fallback_chain_names_each_state_it_passed() {
    let manifest = manifest(&whole(
        r#""idle": { "procedural": "breathe" }, "walk": { "clip": "walk" },
           "run": { "fallback": "walk" }, "critical": { "fallback": "melee_heavy" },
           "melee_heavy": { "fallback": "melee" }, "melee": { "procedural": "strike" }"#,
    ));
    manifest.validate().expect("the manifest is whole");
    let run = manifest.resolve(AnimState::Run).expect("run plays");
    assert_eq!(run.motion, Motion::Clip("walk".to_owned()));
    assert_eq!(run.fallbacks, vec![AnimState::Run]);
    assert_eq!(run.motion.log_name(), "walk");
    let critical = manifest
        .resolve(AnimState::Critical)
        .expect("critical plays");
    assert_eq!(critical.motion, Motion::Procedural(Procedural::Strike));
    assert_eq!(critical.motion.log_name(), "procedural:strike");
    assert_eq!(
        critical.fallbacks,
        vec![AnimState::Critical, AnimState::MeleeHeavy]
    );
}

#[test]
fn a_fallback_loop_or_a_missing_state_is_refused() {
    let looping = manifest(&whole(
        r#""idle": { "fallback": "walk" }, "walk": { "fallback": "idle" }"#,
    ));
    assert_eq!(looping.resolve(AnimState::Idle), None);
    assert!(matches!(
        looping.validate(),
        Err(ModelManifestError::UnresolvedState { .. })
    ));
    let missing = manifest(r#""idle": { "procedural": "breathe" }"#);
    assert_eq!(
        missing.validate(),
        Err(ModelManifestError::UnresolvedState {
            state: AnimState::Walk
        })
    );
}

#[test]
fn a_state_naming_an_unlisted_clip_is_refused() {
    let manifest = manifest(&whole(
        r#""idle": { "procedural": "breathe" }, "cast": { "clip": "cast" }"#,
    ));
    assert_eq!(
        manifest.validate(),
        Err(ModelManifestError::UnknownClip {
            state: AnimState::Cast,
            clip: "cast".to_owned()
        })
    );
}

#[test]
fn art_naming_an_unlisted_character_is_refused() {
    let mut manifest = manifest(&whole(r#""idle": { "procedural": "breathe" }"#));
    manifest
        .art
        .insert("tamsin".to_owned(), "tamsin".to_owned());
    assert_eq!(
        manifest.validate(),
        Err(ModelManifestError::UnknownCharacter {
            art: "tamsin".to_owned(),
            character: "tamsin".to_owned()
        })
    );
}

#[test]
fn a_character_of_a_species_the_heights_table_lacks_at_its_size_is_refused() {
    let mut manifest = manifest(&whole(r#""idle": { "procedural": "breathe" }"#));
    let maren = manifest.characters.get_mut("maren").expect("maren");
    assert_eq!(maren.height_m(), Some(1.75));
    // Dwarves are Medium only (SRD 5.2.1).
    maren.species = Some("dwarf".to_owned());
    maren.size = crate::wire::CreatureSize::Small;
    assert_eq!(
        manifest.validate(),
        Err(ModelManifestError::UnknownSpecies {
            character: "maren".to_owned(),
            species: "dwarf".to_owned()
        })
    );
}

#[test]
fn a_monster_without_a_playable_species_stands_at_its_size_height() {
    let mut manifest = manifest(&whole(r#""idle": { "procedural": "breathe" }"#));
    let ogre = manifest.characters.get_mut("maren").expect("maren");
    ogre.species = None;
    ogre.size = crate::wire::CreatureSize::Large;
    assert_eq!(ogre.height_m(), Some(2.8));
    manifest
        .validate()
        .expect("a monster with no playable species validates at its size height");
}

#[test]
fn manifest_rejects_traversal_absolute_backslash_and_control_paths() {
    let bad_paths = [
        "",
        "../secret.json",
        "clips/../../secret.json",
        "/etc/passwd",
        "./skeletons.json",
        "clips\\walk.clip.json",
        "C:/Windows/win.ini",
        "clips/walk\n.json",
        "clips/walk\0.json",
    ];
    for bad in bad_paths {
        let mut m = manifest(&whole(r#""idle": { "procedural": "breathe" }"#));
        m.skeletons = bad.to_owned();
        assert!(
            matches!(
                m.validate(),
                Err(ModelManifestError::BadPath { ref field, .. }) if field == "skeletons"
            ),
            "skeletons={bad:?} must be rejected"
        );

        let mut m = manifest(&whole(r#""idle": { "procedural": "breathe" }"#));
        m.characters.get_mut("maren").expect("maren").model = bad.to_owned();
        assert!(
            matches!(
                m.validate(),
                Err(ModelManifestError::BadPath { ref field, .. })
                    if field == "characters.maren.model"
            ),
            "model={bad:?} must be rejected"
        );

        let mut m = manifest(&whole(r#""idle": { "procedural": "breathe" }"#));
        m.clips.get_mut("walk").expect("walk").file = bad.to_owned();
        assert!(
            matches!(
                m.validate(),
                Err(ModelManifestError::BadPath { ref field, .. })
                    if field == "clips.walk.file"
            ),
            "clip file={bad:?} must be rejected"
        );
    }
}

#[test]
fn variant_clip_pools_cycle_deterministically_by_variant_index() {
    let mut m = manifest(&whole(r#""idle": { "procedural": "breathe" }"#));
    for name in ["slash_a", "slash_b", "slash_c"] {
        m.clips.insert(
            name.to_owned(),
            crate::models::ClipEntry {
                file: format!("clips/{name}.clip.json"),
                source: "test".to_owned(),
                speed: 1.0,
                release_s: None,
                from_s: None,
                to_s: None,
                hold: false,
                turn_deg: 0.0,
            },
        );
    }
    m.states.insert(
        AnimState::Melee,
        StateEntry::Clips(vec![
            "slash_a".to_owned(),
            "slash_b".to_owned(),
            "slash_c".to_owned(),
        ]),
    );
    m.validate().expect("clip pool validates");

    let default = AnimProfile::default();
    let names: Vec<String> = (0..6)
        .map(|idx| {
            m.resolve_for(&default, AnimState::Melee, idx)
                .expect("resolves")
                .motion
                .log_name()
        })
        .collect();
    assert_eq!(
        names,
        vec![
            "slash_a", "slash_b", "slash_c", "slash_a", "slash_b", "slash_c"
        ]
    );
}

#[test]
fn resolve_for_follows_four_tier_precedence_and_species_pace_scale() {
    let mut m = manifest(&whole(
        r#""idle": { "procedural": "breathe" }, "walk": { "clip": "walk" }"#,
    ));
    for name in ["heavy_walk", "noble_walk", "sword_parry", "shield_block"] {
        m.clips.insert(
            name.to_owned(),
            crate::models::ClipEntry {
                file: format!("clips/{name}.clip.json"),
                source: "test".to_owned(),
                speed: 1.0,
                release_s: None,
                from_s: None,
                to_s: None,
                hold: false,
                turn_deg: 0.0,
            },
        );
    }
    m.states
        .insert(AnimState::Parry, StateEntry::Clip("sword_parry".to_owned()));
    m.styles.insert(
        "heavy_knight".to_owned(),
        [(
            AnimState::Parry,
            StateEntry::Clip("shield_block".to_owned()),
        )]
        .into_iter()
        .collect(),
    );
    m.styles.insert(
        "duelist".to_owned(),
        [(AnimState::Walk, StateEntry::Clip("noble_walk".to_owned()))]
            .into_iter()
            .collect(),
    );
    m.class_styles
        .insert("fighter".to_owned(), "heavy_knight".to_owned());
    m.species_locomotion.insert(
        "dwarf".to_owned(),
        SpeciesLocomotion {
            walk: Some("heavy_walk".to_owned()),
            run: None,
            idle: None,
            pace_scale: 0.9,
        },
    );
    m.species_locomotion.insert(
        "elf".to_owned(),
        SpeciesLocomotion {
            walk: Some("noble_walk".to_owned()),
            run: None,
            idle: None,
            pace_scale: 1.08,
        },
    );
    m.validate().expect("extended manifest validates");

    // Tier 4: base fallback.
    let base = AnimProfile::default();
    assert_eq!(
        m.resolve_for(&base, AnimState::Walk, 0)
            .expect("base walk")
            .motion,
        Motion::Clip("walk".to_owned())
    );
    assert_eq!(m.pace_scale_for(&base), 1.0);

    // Tier 3: species locomotion when style does not override Walk.
    let dwarf_fighter = AnimProfile {
        class_id: Some("fighter".to_owned()),
        species_id: Some("dwarf".to_owned()),
        anim_style: None,
    };
    assert_eq!(
        m.resolve_for(&dwarf_fighter, AnimState::Walk, 0)
            .expect("dwarf walk")
            .motion,
        Motion::Clip("heavy_walk".to_owned())
    );
    assert!((m.pace_scale_for(&dwarf_fighter) - 0.9).abs() < 1e-6);

    // Tier 2: class_id -> class_styles overrides base Parry.
    assert_eq!(
        m.resolve_for(&dwarf_fighter, AnimState::Parry, 0)
            .expect("fighter parry")
            .motion,
        Motion::Clip("shield_block".to_owned())
    );

    // Tier 1: explicit anim_style overrides both class_id and species_locomotion.
    let dwarf_duelist = AnimProfile {
        class_id: Some("fighter".to_owned()),
        species_id: Some("dwarf".to_owned()),
        anim_style: Some("duelist".to_owned()),
    };
    assert_eq!(
        m.resolve_for(&dwarf_duelist, AnimState::Walk, 0)
            .expect("duelist walk")
            .motion,
        Motion::Clip("noble_walk".to_owned())
    );
    assert_eq!(
        m.resolve_for(&dwarf_duelist, AnimState::Parry, 0)
            .expect("duelist falls through to base parry")
            .motion,
        Motion::Clip("sword_parry".to_owned())
    );
}

#[test]
fn anim_profile_maps_stock_creature_kinds_and_respects_visual_overrides() {
    assert_eq!(SrdClass::ALL.len(), 12);
    assert_eq!(SrdSpecies::ALL.len(), 9);
    assert_eq!(AnimStyle::ALL.len(), 10);

    let goblin = AnimProfile::from_combatant("goblin", None);
    assert_eq!(goblin.anim_style.as_deref(), Some("rogue_prowl"));

    let orc = AnimProfile::from_combatant("orc", None);
    assert_eq!(orc.species_id.as_deref(), Some("orc"));
    assert_eq!(orc.anim_style.as_deref(), Some("berserker"));

    let wizard = AnimProfile::from_combatant("wizard", None);
    assert_eq!(wizard.class_id.as_deref(), Some("wizard"));

    let visual = CombatantVisual {
        class_id: Some("Paladin".to_owned()),
        species_id: Some("Elf".to_owned()),
        anim_style: Some("duelist".to_owned()),
        ..CombatantVisual::default()
    };
    let hero = AnimProfile::from_combatant("fighter_melee", Some(&visual));
    assert_eq!(hero.class_id.as_deref(), Some("paladin"));
    assert_eq!(hero.species_id.as_deref(), Some("elf"));
    assert_eq!(hero.anim_style.as_deref(), Some("duelist"));
}

#[test]
fn validation_rejects_empty_clip_pools_unknown_styles_and_bad_species_locomotion() {
    let mut empty_pool = manifest(&whole(r#""idle": { "procedural": "breathe" }"#));
    empty_pool
        .states
        .insert(AnimState::Melee, StateEntry::Clips(Vec::new()));
    assert_eq!(
        empty_pool.validate(),
        Err(ModelManifestError::UnresolvedState {
            state: AnimState::Melee
        })
    );

    let mut bad_style = manifest(&whole(r#""idle": { "procedural": "breathe" }"#));
    bad_style
        .class_styles
        .insert("fighter".to_owned(), "nonexistent".to_owned());
    assert_eq!(
        bad_style.validate(),
        Err(ModelManifestError::UnknownStyle {
            class: "fighter".to_owned(),
            style: "nonexistent".to_owned(),
        })
    );

    let mut bad_pace = manifest(&whole(r#""idle": { "procedural": "breathe" }"#));
    bad_pace.species_locomotion.insert(
        "orc".to_owned(),
        SpeciesLocomotion {
            walk: Some("walk".to_owned()),
            run: None,
            idle: None,
            pace_scale: 0.2,
        },
    );
    assert_eq!(
        bad_pace.validate(),
        Err(ModelManifestError::BadSpeciesLocomotion {
            species: "orc".to_owned(),
        })
    );

    let mut bad_species_clip = manifest(&whole(r#""idle": { "procedural": "breathe" }"#));
    bad_species_clip.species_locomotion.insert(
        "elf".to_owned(),
        SpeciesLocomotion {
            walk: Some("missing_walk".to_owned()),
            run: None,
            idle: None,
            pace_scale: 1.08,
        },
    );
    assert_eq!(
        bad_species_clip.validate(),
        Err(ModelManifestError::UnknownClip {
            state: AnimState::Walk,
            clip: "missing_walk".to_owned(),
        })
    );
}
