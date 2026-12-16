//! Inline unit tests for authored parsing, prompt safety, session path isolation, and Pass-1 spine checks.

use serde_json::{Value, json};

use super::parse::parse_authored;
use super::types::StoryError;

#[test]
fn authored_characters_must_be_objects_before_the_host_marks_them_new() {
    for invalid in [json!(42), json!([]), Value::Null] {
        let result = parse_authored(json!({ "characters": [invalid] }), &[]);
        assert!(matches!(
            result,
            Err(StoryError::MalformedAnswer { reason }) if reason == "a character is not an object"
        ));
    }
}

mod prompt_safety_tests {
    use super::super::prompts::{
        CONTENT_SAFETY_DIRECTIVE, MOVES_INSTRUCTION, SPINE_INSTRUCTION, STORY_INSTRUCTION,
        WAYS_INSTRUCTION, WEAVE_INSTRUCTION,
    };

    #[test]
    fn all_storyteller_prompts_enforce_nsfw_ban_and_srd_5_2_1_zero_wotc_pi() {
        for (name, prompt) in [
            ("WAYS_INSTRUCTION", WAYS_INSTRUCTION),
            ("STORY_INSTRUCTION", STORY_INSTRUCTION),
            ("SPINE_INSTRUCTION", SPINE_INSTRUCTION),
            ("WEAVE_INSTRUCTION", WEAVE_INSTRUCTION),
            ("MOVES_INSTRUCTION", MOVES_INSTRUCTION),
        ] {
            assert!(
                prompt.contains(CONTENT_SAFETY_DIRECTIVE),
                "{name} must embed CONTENT_SAFETY_DIRECTIVE"
            );
            let lower = prompt.to_ascii_lowercase();
            assert!(
                lower.contains("nsfw") && lower.contains("sexually explicit"),
                "{name} must ban NSFW / sexually explicit content"
            );
            assert!(
                lower.contains("srd 5.2.1") && lower.contains("product identity"),
                "{name} must require SRD 5.2.1 and forbid WotC Product Identity"
            );
        }
    }
}

mod session_isolation_tests {
    use std::sync::Arc;

    use crate::persona::emotions::EMOTIONS_DIRECTORY;
    use crate::state::AppState;

    use super::super::storage::{story_made_path, story_path, write_story_file};
    use super::super::types::{STORY_FILE, STORY_MADE_FILE};

    fn test_base_state(dir: &std::path::Path) -> AppState {
        let assets = dir.join("assets");
        let pkg = dir.join("pkg");
        std::fs::create_dir_all(&assets).expect("assets dir");
        std::fs::create_dir_all(&pkg).expect("pkg dir");
        let log = Arc::new(crate::event_log::EventLog::default());
        AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.to_path_buf(),
            crate::playground::PlaygroundFiles::new(assets, pkg),
        )
    }

    #[test]
    fn distinct_sessions_resolve_isolated_story_and_story_made_paths() {
        let dir = tempfile::tempdir().expect("temp dir");
        let base = test_base_state(dir.path());
        let assets = base.playground().files().assets().to_path_buf();

        assert_eq!(
            story_path(&base),
            assets.join(EMOTIONS_DIRECTORY).join(STORY_FILE)
        );
        assert_eq!(
            story_made_path(&base),
            assets.join(EMOTIONS_DIRECTORY).join(STORY_MADE_FILE)
        );

        let sid_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let sid_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let state_a = AppState::new_for_session(
            &base,
            sid_a.to_owned(),
            assets.join("sessions").join(sid_a).join("players"),
        );
        let state_b = AppState::new_for_session(
            &base,
            sid_b.to_owned(),
            assets.join("sessions").join(sid_b).join("players"),
        );

        let path_a = story_path(&state_a);
        let path_b = story_path(&state_b);
        assert_ne!(path_a, path_b);
        assert_eq!(
            path_a,
            assets
                .join("sessions")
                .join(sid_a)
                .join(EMOTIONS_DIRECTORY)
                .join(STORY_FILE)
        );
        assert_eq!(
            path_b,
            assets
                .join("sessions")
                .join(sid_b)
                .join(EMOTIONS_DIRECTORY)
                .join(STORY_FILE)
        );
        assert_eq!(
            story_made_path(&state_a),
            assets
                .join("sessions")
                .join(sid_a)
                .join(EMOTIONS_DIRECTORY)
                .join(STORY_MADE_FILE)
        );
        assert_ne!(story_made_path(&state_a), story_made_path(&state_b));

        // Writing to session A creates its parent folder without touching session B.
        write_story_file(&path_a, "{}").expect("writes session A story");
        assert!(path_a.exists());
        assert!(!path_b.exists());
    }
}

mod check_spine_tests {
    use serde_json::{Value, json};

    use super::super::parse::check_spine_answer;

    fn valid_spine() -> Value {
        json!({
            "genre": "mystery",
            "title": "The Stolen Seal",
            "hook": "The town seal vanished from the harbour counting house.",
            "truth": "The harbour merchant hid the seal inside the watchman's satchel.",
            "culprit": "harbour_merchant",
            "motive": "The watchman spotted him bribing the river gate.",
            "closing_questions": ["Who took the town seal?"],
            "characters": [
                {
                    "id": "watchman",
                    "name": "Kael",
                    "new": false,
                    "part": "accused",
                    "role": "A river-gate watchman.",
                    "secrets": []
                },
                {
                    "id": "harbour_merchant",
                    "name": "Oswin Tarr",
                    "new": true,
                    "part": "framer",
                    "role": "A merchant with unpaid guild debts.",
                    "secrets": [{
                        "id": "planted_seal",
                        "text": "He slipped the town seal into the watchman's satchel.",
                        "sensitivity": "critical",
                        "reveal_conditions": ["confronted with the gate ledger"],
                        "known_by": ["harbour_merchant"]
                    }]
                }
            ],
            "bonds": [{
                "from": "harbour_merchant",
                "to": "watchman",
                "kind": "rival",
                "history": "Argued over harbour tolls last winter.",
                "public": true
            }]
        })
    }

    #[test]
    fn check_spine_accepts_valid_pass_one_spine() {
        let cast = vec!["watchman".to_owned()];
        let spine = valid_spine();
        assert!(check_spine_answer(&spine, &cast, &[], false).is_ok());
    }

    #[test]
    fn check_spine_rejects_invalid_secret_id_and_unknown_known_by() {
        let cast = vec!["watchman".to_owned()];

        let mut bad_secret_id = valid_spine();
        bad_secret_id["characters"][1]["secrets"][0]["id"] = json!("Bad Secret!");
        let err = check_spine_answer(&bad_secret_id, &cast, &[], false)
            .expect_err("non-plain secret.id must fail Pass 1");
        assert!(err.to_string().contains("not a plain id"), "got: {err}");

        let mut unknown_knower = valid_spine();
        unknown_knower["characters"][1]["secrets"][0]["known_by"] = json!(["ghost_witness"]);
        let err = check_spine_answer(&unknown_knower, &cast, &[], false)
            .expect_err("unknown known_by id must fail Pass 1");
        assert!(err.to_string().contains("ghost_witness"), "got: {err}");

        let mut empty_reveal = valid_spine();
        empty_reveal["characters"][1]["secrets"][0]["reveal_conditions"] = json!([]);
        let err = check_spine_answer(&empty_reveal, &cast, &[], false)
            .expect_err("empty reveal_conditions must fail Pass 1");
        assert!(err.to_string().contains("reveal_conditions"), "got: {err}");
    }

    #[test]
    fn check_spine_rejects_empty_hook_truth_or_motive() {
        let cast = vec!["watchman".to_owned()];
        for field in ["hook", "truth", "motive"] {
            let mut broken = valid_spine();
            broken[field] = json!("   ");
            let err = check_spine_answer(&broken, &cast, &[], false)
                .expect_err("blank spine field must fail Pass 1");
            assert!(
                err.to_string().contains(field),
                "expected error mentioning {field}, got: {err}"
            );
        }
    }
}
