mod reaction_window_tests {
    use df_types::RevisionLabel;

    use crate::checkpoint::{
        CheckpointError, ContentDigest, EntityId, Provocation, REACTION_WINDOW_MILLIS,
        ReactionWindow, RecordId, TacticalSnapshot,
    };

    fn snapshot(rules: &[u8]) -> TacticalSnapshot {
        let label = |text| RevisionLabel::new(Some(text)).unwrap();
        TacticalSnapshot {
            schema: 1,
            source_revision: label("source"),
            scene_digest: ContentDigest([1; 32]),
            scene: b"{}".to_vec(),
            layout: label("layout"),
            actors: vec![
                (1, EntityId::from_bytes(&[1; 16]).unwrap()),
                (3, EntityId::from_bytes(&[3; 16]).unwrap()),
            ],
            state: rules.to_vec(),
        }
    }

    fn window(opened: i64) -> ReactionWindow {
        ReactionWindow {
            reaction: RecordId::from_bytes(&[7; 16]).unwrap(),
            reactor: 1,
            provoker: 3,
            provocation: Provocation::Move,
            opened_unix_ms: opened,
            deadline_unix_ms: opened + REACTION_WINDOW_MILLIS,
        }
    }

    #[test]
    fn a_snapshot_written_before_reaction_windows_reads_as_rules_bytes_without_a_window() {
        let old = snapshot(br#"{"version":2,"pending":null}"#);
        assert_eq!(old.rules_state(), old.state.as_slice());
        assert_eq!(old.reaction_window(), Ok(None));
    }

    #[test]
    fn the_reaction_window_round_trips_beside_the_rules_bytes_and_clears_back_to_them() {
        let rules = br#"{"version":2,"pending":{"actor":3}}"#;
        let mut saved = snapshot(rules);
        let opened = window(1_760_000_000_000);
        saved.set_reaction_window(Some(&opened));
        assert_eq!(saved.rules_state(), rules);
        assert_eq!(saved.reaction_window(), Ok(Some(opened)));
        // New rules bytes keep the window; only an explicit clear removes it.
        saved.set_rules_state(br#"{"version":2}"#.to_vec());
        assert_eq!(saved.rules_state(), br#"{"version":2}"#);
        assert_eq!(saved.reaction_window(), Ok(Some(opened)));
        saved.set_reaction_window(None);
        assert_eq!(saved.state, br#"{"version":2}"#);
        assert_eq!(saved.reaction_window(), Ok(None));
    }

    #[test]
    fn a_reaction_window_longer_than_the_answer_window_or_backwards_is_refused() {
        let mut saved = snapshot(b"{}");
        let mut long = window(1_000);
        long.deadline_unix_ms += 1;
        saved.set_reaction_window(Some(&long));
        assert_eq!(saved.reaction_window(), Err(CheckpointError::InvalidTime));
        let mut backwards = window(1_000);
        backwards.deadline_unix_ms = backwards.opened_unix_ms;
        saved.set_reaction_window(Some(&backwards));
        assert_eq!(saved.reaction_window(), Err(CheckpointError::InvalidTime));
    }
}
