use crate::models::{AnimState, ModelManifest, ModelManifestError, Motion, Procedural};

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
    maren.species = "dwarf".to_owned();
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
