use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use super::config::{
    BACKEND_VARIABLE, BM25_WEIGHT_VARIABLE, DOSSIER_THRESHOLD_VARIABLE,
    EMBEDDINGS_ENABLED_VARIABLE, ENTITY_WEIGHT_VARIABLE, MAX_CONTEXT_CHARS_VARIABLE,
    MAX_HISTORY_FACTS_VARIABLE, MAX_NPC_FACTS_VARIABLE, MAX_PROMPT_FACTS_VARIABLE,
    MAX_ROOM_BEATS_VARIABLE, MemoryBackend, MemoryEngineConfig, RECENCY_WEIGHT_VARIABLE,
    SALIENCE_WEIGHT_VARIABLE, VECTOR_WEIGHT_VARIABLE,
};
use super::index::InMemoryFactGraph;
use super::retrieval::{RetrievalQuery, retrieve_context};
use super::store::{
    AsyncStoryMemoryStore, EmbeddingPort, FakeEmbeddingProvider, MemoryError,
    NoopEmbeddingProvider, StoryMemoryStore, SyncStoreAsyncAdapter,
};
use super::types::{
    Attitude, BeliefConfidence, BeliefSource, CharacterBackstoryProfile, EmotionalState,
    EmotionalTone, EntityCard, EntityDossier, EntityKind, EntityStatus, FactDelta, FactKind,
    FactStatus, FactVisibility, MemoryAudience, NewFact, NpcBelief, VoiceProfile, WitnessedBeat,
    WorldHistoryEntry,
};

fn make_entity(id: &str, kind: EntityKind, name: &str, place: Option<&str>) -> EntityCard {
    EntityCard {
        id: id.to_owned(),
        kind,
        display_name: name.to_owned(),
        aliases: Vec::new(),
        status: EntityStatus::Alive,
        location_id: place.map(str::to_owned),
        faction_id: None,
        summary: format!("{name} summary"),
        look: Some(format!("{name} wears a salt-stained cloak.")),
        visual_condition: None,
        voice: Some(VoiceProfile {
            rhythm: "clipped".to_owned(),
            diction: "harbor slang".to_owned(),
            verbal_tics: vec!["mind the tide".to_owned()],
            voice_pack: Some("dockhand_low".to_owned()),
            voice_gender: Some("male".to_owned()),
            voice_age: Some("middle".to_owned()),
        }),
        motivations: vec!["keep the pier solvent".to_owned()],
        flaws_or_sore_spots: vec!["hates customs inspectors".to_owned()],
        backstory: Some("Grew up hauling lantern oil.".to_owned()),
        backstory_profile: None,
        emotional_state: EmotionalState::default(),
        attitude: Attitude::Neutral,
        rapport: 0,
        created_turn: 1,
        updated_turn: 1,
    }
}

fn make_fact(
    id: Option<&str>,
    kind: FactKind,
    subject: &str,
    text: &str,
    place: Option<&str>,
    visibility: FactVisibility,
    (salience, world_min, turn): (u8, u64, u32),
) -> NewFact {
    NewFact {
        id: id.map(str::to_owned),
        kind,
        text: text.to_owned(),
        subject_id: subject.to_owned(),
        related_ids: Vec::new(),
        place_id: place.map(str::to_owned),
        witness_ids: Vec::new(),
        visibility,
        salience,
        valid_from_world_min: world_min,
        created_turn: turn,
        source_turn_seq: u64::from(turn),
        reveal_conditions: None,
        embedding: None,
    }
}

#[test]
fn closed_enum_keys_match_serde_names_and_roundtrip() {
    for kind in EntityKind::ALL {
        let json = serde_json::to_string(&kind).unwrap();
        assert_eq!(json, format!("\"{}\"", kind.key()));
        assert_eq!(EntityKind::from_key(kind.key()), Some(kind));
    }
    for status in EntityStatus::ALL {
        let json = serde_json::to_string(&status).unwrap();
        assert_eq!(json, format!("\"{}\"", status.key()));
        assert_eq!(EntityStatus::from_key(status.key()), Some(status));
    }
    for attitude in Attitude::ALL {
        let json = serde_json::to_string(&attitude).unwrap();
        assert_eq!(json, format!("\"{}\"", attitude.key()));
        assert_eq!(Attitude::from_key(attitude.key()), Some(attitude));
    }
    for kind in FactKind::ALL {
        let json = serde_json::to_string(&kind).unwrap();
        assert_eq!(json, format!("\"{}\"", kind.key()));
        assert_eq!(FactKind::from_key(kind.key()), Some(kind));
    }
    for status in FactStatus::ALL {
        let json = serde_json::to_string(&status).unwrap();
        assert_eq!(json, format!("\"{}\"", status.key()));
        assert_eq!(FactStatus::from_key(status.key()), Some(status));
    }
    for confidence in BeliefConfidence::ALL {
        let json = serde_json::to_string(&confidence).unwrap();
        assert_eq!(json, format!("\"{}\"", confidence.key()));
        assert_eq!(
            BeliefConfidence::from_key(confidence.key()),
            Some(confidence)
        );
    }
    for backend in MemoryBackend::ALL {
        let json = serde_json::to_string(&backend).unwrap();
        assert_eq!(json, format!("\"{}\"", backend.key()));
        assert_eq!(MemoryBackend::from_key(backend.key()), Some(backend));
    }
    let valid_deliveries = [
        "neutral",
        "warm",
        "amused",
        "hushed",
        "weary",
        "urgent",
        "frightened",
        "solemn",
        "sarcastic",
        "angry",
        "shouting",
        "whisper",
    ];
    for tone in EmotionalTone::ALL {
        let json = serde_json::to_string(&tone).unwrap();
        assert_eq!(json, format!("\"{}\"", tone.key()));
        assert_eq!(EmotionalTone::from_key(tone.key()), Some(tone));
        assert_eq!(
            EmotionalTone::from_key(&format!("  {}  ", tone.key().to_uppercase())),
            Some(tone)
        );
        assert!(valid_deliveries.contains(&tone.default_delivery_key()));
    }
    assert_eq!(EmotionalTone::from_key("unknown_emotion"), None);
    assert_eq!(EmotionalTone::Calm.suggested_v3_cue(50), None);
    assert_eq!(
        EmotionalTone::Grieving.suggested_v3_cue(50),
        Some("[sighs heavily]")
    );
    assert_eq!(
        EmotionalTone::Grieving.suggested_v3_cue(85),
        Some("[voice trembling]")
    );
    assert_eq!(EmotionalTone::Furious.default_delivery_key(), "shouting");
    assert_eq!(
        EmotionalTone::Furious.suggested_v3_cue(95),
        Some("[shouts]")
    );
    assert_eq!(EmotionalTone::Bitter.default_delivery_key(), "sarcastic");
    assert_eq!(EmotionalTone::Bitter.suggested_v3_cue(60), Some("[scoffs]"));
}

#[test]
fn character_backstory_and_emotional_state_shift_settle_and_rewind_losslessly() {
    let empty_profile = CharacterBackstoryProfile::default();
    assert!(empty_profile.is_empty());

    let mood_only = CharacterBackstoryProfile {
        baseline_mood: EmotionalTone::Guarded,
        ..CharacterBackstoryProfile::default()
    };
    assert!(!mood_only.is_empty());

    let profile = CharacterBackstoryProfile {
        formative_wound_or_loss: "Lost his brother's cutter on the reef.".to_owned(),
        core_drive_or_pride: "Never lets a dockhand sail unlit.".to_owned(),
        emotional_triggers: vec!["reckless captains".to_owned()],
        coping_style: "deflects with gruff harbor rules".to_owned(),
        speech_cadence: "clipped, salt-dry sentences".to_owned(),
        baseline_mood: EmotionalTone::Weary,
    };
    assert!(!profile.is_empty());

    let calm_base = EmotionalState::from_baseline(EmotionalTone::Calm);
    assert_eq!(calm_base.primary_emotion, EmotionalTone::Calm);
    assert_eq!(calm_base.intensity, 25);

    let weary_base = EmotionalState::from_baseline(EmotionalTone::Weary);
    assert_eq!(weary_base.primary_emotion, EmotionalTone::Weary);
    assert_eq!(weary_base.intensity, 40);

    let mut graph = InMemoryFactGraph::new();
    let mut npc = make_entity(
        "npc:orrin_pike",
        EntityKind::Npc,
        "Orrin Pike",
        Some("place:salt_pier"),
    );
    npc.aliases = vec!["Old Orrin".to_owned()];
    npc.backstory_profile = Some(profile);
    npc.emotional_state = weary_base;
    graph.upsert_entity(npc);
    graph.upsert_entity(make_entity(
        "hero:bram",
        EntityKind::Hero,
        "Bram",
        Some("place:salt_pier"),
    ));

    // Apply emotion shift via alias + rapport drop into Hostile + hero feeling normalization.
    graph
        .apply_delta(FactDelta::UpdateEntityEmotion {
            entity_id: "Old Orrin".to_owned(),
            emotion: EmotionalTone::Furious,
            intensity: 140,
            underlying_feeling: Some("afraid another crew will drown".to_owned()),
            triggered_by: Some("Bram mocked the reef beacons".to_owned()),
            rapport_delta: -50,
            target_hero_id: Some("Bram".to_owned()),
            hero_feeling: Some("resentful of Bram's recklessness".to_owned()),
            turn: 3,
        })
        .unwrap();

    let orrin = graph.entity("npc:orrin_pike").unwrap();
    assert_eq!(
        orrin.emotional_state.primary_emotion,
        EmotionalTone::Furious
    );
    assert_eq!(orrin.emotional_state.intensity, 100);
    assert_eq!(
        orrin.emotional_state.underlying_feeling.as_deref(),
        Some("afraid another crew will drown")
    );
    assert_eq!(
        orrin.emotional_state.triggered_by.as_deref(),
        Some("Bram mocked the reef beacons")
    );
    assert_eq!(
        orrin
            .emotional_state
            .toward_heroes
            .get("hero:bram")
            .map(String::as_str),
        Some("resentful of Bram's recklessness")
    );
    assert_eq!(orrin.emotional_state.last_shift_turn, 3);
    assert_eq!(orrin.rapport, -50);
    assert_eq!(orrin.attitude, Attitude::Hostile);
    assert_eq!(orrin.updated_turn, 3);

    // Positive shift crosses thresholds cleanly up to Friendly.
    graph
        .apply_delta(FactDelta::UpdateEntityEmotion {
            entity_id: "npc:orrin_pike".to_owned(),
            emotion: EmotionalTone::Warm,
            intensity: 60,
            underlying_feeling: None,
            triggered_by: Some("Bram patched the lantern housing".to_owned()),
            rapport_delta: 100,
            target_hero_id: Some("hero:bram".to_owned()),
            hero_feeling: Some("grudgingly respects Bram".to_owned()),
            turn: 6,
        })
        .unwrap();
    let orrin_warm = graph.entity("npc:orrin_pike").unwrap();
    assert_eq!(orrin_warm.rapport, 50);
    assert_eq!(orrin_warm.attitude, Attitude::Friendly);
    assert_eq!(
        orrin_warm.emotional_state.primary_emotion,
        EmotionalTone::Warm
    );
    assert_eq!(
        orrin_warm.emotional_state.underlying_feeling.as_deref(),
        Some("afraid another crew will drown")
    );

    // Snapshot roundtrip preserves backstory_profile and emotional_state.
    let snapshot = graph.snapshot_json().unwrap();
    let mut restored = InMemoryFactGraph::from_snapshot_json(&snapshot).unwrap();
    assert_eq!(
        restored.entity("npc:orrin_pike").unwrap().emotional_state,
        orrin_warm.emotional_state
    );

    // Rewind to turn 4 rolls back turn 6 shift, restoring turn 3 Furious/Hostile state.
    restored.rewind_to_turn_seq(4);
    let rewound = restored.entity("npc:orrin_pike").unwrap();
    assert_eq!(
        rewound.emotional_state.primary_emotion,
        EmotionalTone::Furious
    );
    assert_eq!(rewound.emotional_state.intensity, 100);
    assert_eq!(rewound.rapport, -50);
    assert_eq!(rewound.attitude, Attitude::Hostile);

    // Settle toward baseline (Weary) with decay_turns = 4 from last_shift_turn = 3.
    assert_eq!(restored.settle_npc_emotions(6, 4), 0);
    assert_eq!(restored.settle_npc_emotions(7, 4), 1); // 100 -> 85
    assert_eq!(
        restored
            .entity("npc:orrin_pike")
            .unwrap()
            .emotional_state
            .intensity,
        85
    );
    assert_eq!(restored.settle_npc_emotions(8, 4), 1); // 85 -> 70
    assert_eq!(restored.settle_npc_emotions(9, 4), 1); // 70 -> 55
    assert_eq!(restored.settle_npc_emotions(10, 4), 1); // 55 -> 40
    assert_eq!(
        restored
            .entity("npc:orrin_pike")
            .unwrap()
            .emotional_state
            .primary_emotion,
        EmotionalTone::Furious
    );
    assert_eq!(restored.settle_npc_emotions(11, 4), 1); // 40 -> 35 -> Weary
    let settled = restored.entity("npc:orrin_pike").unwrap();
    assert_eq!(settled.emotional_state.intensity, 35);
    assert_eq!(
        settled.emotional_state.primary_emotion,
        EmotionalTone::Weary
    );
    assert_eq!(settled.emotional_state.triggered_by, None);
    assert_eq!(restored.settle_npc_emotions(12, 4), 0);

    // Legacy EntityCard JSON without backstory_profile or emotional_state deserializes cleanly.
    let legacy_json = r#"{
        "id": "npc:legacy",
        "kind": "npc",
        "display_name": "Legacy Dockhand"
    }"#;
    let legacy_card: EntityCard = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(legacy_card.backstory_profile, None);
    assert_eq!(legacy_card.emotional_state, EmotionalState::default());
}

#[test]
fn config_from_lookup_parses_clamps_and_never_panics_on_invalid_values() {
    let valid: HashMap<&str, &str> = HashMap::from([
        (MAX_PROMPT_FACTS_VARIABLE, "48"),
        (MAX_NPC_FACTS_VARIABLE, "20"),
        (MAX_HISTORY_FACTS_VARIABLE, "10"),
        (MAX_ROOM_BEATS_VARIABLE, "12"),
        (DOSSIER_THRESHOLD_VARIABLE, "18"),
        (BM25_WEIGHT_VARIABLE, "0.60"),
        (VECTOR_WEIGHT_VARIABLE, "0.40"),
        (ENTITY_WEIGHT_VARIABLE, "0.30"),
        (SALIENCE_WEIGHT_VARIABLE, "0.20"),
        (RECENCY_WEIGHT_VARIABLE, "0.10"),
        (MAX_CONTEXT_CHARS_VARIABLE, "16000"),
        (EMBEDDINGS_ENABLED_VARIABLE, "true"),
        (BACKEND_VARIABLE, "postgres"),
    ]);
    let cfg = MemoryEngineConfig::from_lookup(|key| valid.get(key).map(|v| (*v).to_owned()));
    assert_eq!(cfg.max_prompt_facts, 48);
    assert_eq!(cfg.max_npc_facts, 20);
    assert_eq!(cfg.max_history_facts, 10);
    assert_eq!(cfg.max_room_beats, 12);
    assert_eq!(cfg.dossier_threshold, 18);
    assert!((cfg.bm25_weight - 0.60).abs() < 1e-6);
    assert!((cfg.vector_weight - 0.40).abs() < 1e-6);
    assert!(cfg.embeddings_enabled);
    assert_eq!(cfg.backend, MemoryBackend::Postgres);

    let hostile: HashMap<&str, &str> = HashMap::from([
        (MAX_PROMPT_FACTS_VARIABLE, "0"),
        (MAX_NPC_FACTS_VARIABLE, "999999"),
        (MAX_HISTORY_FACTS_VARIABLE, "not-a-number"),
        (MAX_ROOM_BEATS_VARIABLE, "5000"),
        (DOSSIER_THRESHOLD_VARIABLE, "0"),
        (BM25_WEIGHT_VARIABLE, "NaN"),
        (VECTOR_WEIGHT_VARIABLE, "inf"),
        (ENTITY_WEIGHT_VARIABLE, "-5.0"),
        (SALIENCE_WEIGHT_VARIABLE, "99.0"),
        (RECENCY_WEIGHT_VARIABLE, "garbage"),
        (MAX_CONTEXT_CHARS_VARIABLE, "12"),
        (EMBEDDINGS_ENABLED_VARIABLE, "maybe"),
        (BACKEND_VARIABLE, "unknown_db"),
    ]);
    let clamped = MemoryEngineConfig::from_lookup(|key| hostile.get(key).map(|v| (*v).to_owned()));
    let defaults = MemoryEngineConfig::default();
    assert_eq!(clamped.max_prompt_facts, 1);
    assert_eq!(clamped.max_npc_facts, 128);
    assert_eq!(clamped.max_history_facts, defaults.max_history_facts);
    assert_eq!(clamped.max_room_beats, 128);
    assert_eq!(clamped.dossier_threshold, 1);
    assert!((clamped.bm25_weight - defaults.bm25_weight).abs() < 1e-6);
    assert!((clamped.vector_weight - defaults.vector_weight).abs() < 1e-6);
    assert_eq!(clamped.entity_weight, 0.0);
    assert_eq!(clamped.salience_weight, 10.0);
    assert!((clamped.recency_weight - defaults.recency_weight).abs() < 1e-6);
    assert_eq!(clamped.max_context_chars, 512);
    assert_eq!(clamped.embeddings_enabled, defaults.embeddings_enabled);
    assert_eq!(clamped.backend, MemoryBackend::Json);
}

#[test]
fn bitemporal_supersession_preserves_history_and_supports_time_travel() {
    let mut graph = InMemoryFactGraph::new();
    let old_id = graph
        .assert_fact(make_fact(
            Some("fact:ferry_old"),
            FactKind::TradeOrPrice,
            "npc:orrin_pike",
            "Ferry crossing across the salt basin costs 3 silver.",
            Some("place:salt_pier"),
            FactVisibility::Public,
            (3, 10, 1),
        ))
        .unwrap();

    let new_id = graph
        .supersede_fact(
            &old_id,
            make_fact(
                Some("fact:ferry_new"),
                FactKind::TradeOrPrice,
                "npc:orrin_pike",
                "Ferry crossing across the salt basin now costs 7 silver due to storms.",
                Some("place:salt_pier"),
                FactVisibility::Public,
                (3, 60, 5),
            ),
            60,
        )
        .unwrap();

    // Old truth is never deleted; lineage is explicit.
    let old_fact = graph.fact(&old_id).unwrap();
    assert_eq!(old_fact.status, FactStatus::Superseded);
    assert_eq!(old_fact.valid_until_world_min, Some(60));
    assert_eq!(old_fact.superseded_by.as_deref(), Some(new_id.as_str()));

    let at_30: Vec<&str> = graph
        .active_facts_at(30)
        .into_iter()
        .map(|fact| fact.id.as_str())
        .collect();
    assert_eq!(at_30, vec![old_id.as_str()]);

    let at_60: Vec<&str> = graph
        .active_facts_at(60)
        .into_iter()
        .map(|fact| fact.id.as_str())
        .collect();
    assert_eq!(at_60, vec![new_id.as_str()]);

    let current_pack = retrieve_context(
        &graph,
        &RetrievalQuery {
            audience: MemoryAudience::Party,
            query_text: "ferry crossing silver".to_owned(),
            query_embedding: None,
            current_place_id: Some("place:salt_pier".to_owned()),
            present_entity_ids: vec![],
            focus_entity_ids: vec![],
            current_turn: 6,
            current_world_min: None,
        },
        &MemoryEngineConfig::default(),
    );
    assert!(current_pack.room_facts.iter().any(|fact| fact.id == new_id));
    assert!(!current_pack.room_facts.iter().any(|fact| fact.id == old_id));

    let historical_pack = retrieve_context(
        &graph,
        &RetrievalQuery {
            audience: MemoryAudience::Party,
            query_text: "ferry crossing silver".to_owned(),
            query_embedding: None,
            current_place_id: Some("place:salt_pier".to_owned()),
            present_entity_ids: vec![],
            focus_entity_ids: vec![],
            current_turn: 6,
            current_world_min: Some(30),
        },
        &MemoryEngineConfig::default(),
    );
    assert!(
        historical_pack
            .room_facts
            .iter()
            .any(|fact| fact.id == old_id)
    );
    assert!(
        !historical_pack
            .room_facts
            .iter()
            .any(|fact| fact.id == new_id)
    );
}

#[test]
fn sha256_body_digest_deduplicates_active_facts_and_merges_witnesses() {
    let mut graph = InMemoryFactGraph::new();
    let mut first = make_fact(
        None,
        FactKind::RoomFeature,
        "place:salt_pier",
        "Hidden brass trapdoor   behind the hearth",
        Some("place:salt_pier"),
        FactVisibility::WitnessedOnly,
        (2, 15, 2),
    );
    first.witness_ids = vec!["hero:bram".to_owned()];

    let mut duplicate = make_fact(
        None,
        FactKind::RoomFeature,
        "PLACE:SALT_PIER",
        "  hidden brass trapdoor behind the hearth ",
        Some("place:salt_pier"),
        FactVisibility::WitnessedOnly,
        (4, 16, 3),
    );
    duplicate.witness_ids = vec!["hero:lyra".to_owned()];

    let first_id = graph.assert_fact(first).unwrap();
    let second_id = graph.assert_fact(duplicate).unwrap();
    assert_eq!(first_id, second_id);

    let stored = graph.fact(&first_id).unwrap();
    assert_eq!(stored.salience, 4);
    assert_eq!(stored.witness_ids.len(), 2);
    assert_eq!(graph.facts().count(), 1);
}

#[test]
fn entity_aliases_movement_and_status_transitions_stay_consistent() {
    let mut graph = InMemoryFactGraph::new();
    let mut npc = make_entity(
        "npc:orrin_pike",
        EntityKind::Npc,
        "Orrin Pike",
        Some("place:salt_pier"),
    );
    npc.aliases = vec!["Old Orrin".to_owned(), "The Ferryman".to_owned()];
    graph.upsert_entity(npc);

    assert_eq!(
        graph.resolve_entity_id("the ferryman"),
        Some("npc:orrin_pike")
    );
    assert_eq!(
        graph.resolve_entity_id("ORRIN PIKE"),
        Some("npc:orrin_pike")
    );

    graph
        .apply_delta(FactDelta::MoveEntity {
            entity_id: "Old Orrin".to_owned(),
            place_id: "place:sunken_market".to_owned(),
            turn: 4,
        })
        .unwrap();
    assert_eq!(
        graph
            .entity("npc:orrin_pike")
            .unwrap()
            .location_id
            .as_deref(),
        Some("place:sunken_market")
    );

    let cond_id = graph
        .apply_delta(FactDelta::SetEntityStatus {
            entity_id: "npc:orrin_pike".to_owned(),
            status: EntityStatus::Captured,
            reason: "seized by the Tidewardens at dusk".to_owned(),
            turn: 7,
            world_min: 140,
        })
        .unwrap()
        .unwrap();
    assert_eq!(
        graph.entity("npc:orrin_pike").unwrap().status,
        EntityStatus::Captured
    );
    let cond = graph.fact(&cond_id).unwrap();
    assert_eq!(cond.kind, FactKind::Condition);
    assert!(cond.text.contains("captured"));
    assert!(cond.text.contains("Tidewardens"));
}

#[test]
fn late_arriving_npc_and_paired_unauthorized_isolation_are_exact() {
    let mut base = InMemoryFactGraph::new();
    base.upsert_entity(make_entity(
        "npc:mira",
        EntityKind::Npc,
        "Mira",
        Some("place:hearth_room"),
    ));
    base.upsert_entity(make_entity(
        "npc:kess",
        EntityKind::Npc,
        "Kess",
        Some("place:hearth_room"),
    ));
    base.upsert_entity(make_entity(
        "hero:bram",
        EntityKind::Hero,
        "Bram",
        Some("place:hearth_room"),
    ));
    base.upsert_entity(make_entity(
        "hero:lyra",
        EntityKind::Hero,
        "Lyra",
        Some("place:hearth_room"),
    ));

    // Public room fact and party fact.
    base.assert_fact(make_fact(
        Some("fact:public_lantern"),
        FactKind::Lore,
        "place:hearth_room",
        "Blue salt-lanterns flicker when drowned spirits draw near.",
        Some("place:hearth_room"),
        FactVisibility::Public,
        (3, 10, 1),
    ))
    .unwrap();
    base.assert_fact(make_fact(
        Some("fact:party_plan"),
        FactKind::Lead,
        "hero:bram",
        "The party agreed to inspect the lighthouse vault at midnight.",
        Some("place:hearth_room"),
        FactVisibility::Party,
        (4, 12, 2),
    ))
    .unwrap();

    // Witnessed-only fact and beat from Turn 10 when only Bram and Mira were present.
    let mut witnessed = make_fact(
        Some("fact:turn10_whisper"),
        FactKind::Event,
        "hero:bram",
        "Bram whispered the copper key is hidden inside the cracked salt-lantern.",
        Some("place:hearth_room"),
        FactVisibility::WitnessedOnly,
        (4, 100, 10),
    );
    witnessed.witness_ids = vec!["hero:bram".to_owned(), "npc:mira".to_owned()];
    base.assert_fact(witnessed).unwrap();

    base.record_beat(WitnessedBeat {
        id: "beat:10".to_owned(),
        place_id: "place:hearth_room".to_owned(),
        turn: 10,
        source_turn_seq: 10,
        speaker_id: "hero:bram".to_owned(),
        speaker_name: "Bram".to_owned(),
        text: "Hide the copper key inside the cracked salt-lantern before Kess arrives.".to_owned(),
        present_entity_ids: vec!["hero:bram".to_owned(), "npc:mira".to_owned()],
        visibility: FactVisibility::WitnessedOnly,
    });

    // Public dossier + DM dossier (must never leak to NPC or Public).
    base.upsert_dossier(EntityDossier {
        entity_id: "npc:mira".to_owned(),
        audience_tier: "public".to_owned(),
        event_set_hash: "pub-hash".to_owned(),
        covered_fact_count: 1,
        summary: "Mira tends the hearth room.".to_owned(),
        updated_turn: 10,
    });

    // Clone into `augmented` and inject DM-only secrets, private clues, and NPC beliefs
    // stuffed with identical query keywords ("salt-lantern", "copper", "key", "vault").
    let mut augmented = base.clone();
    for index in 0..30 {
        let mut dm_secret = make_fact(
            Some(&format!("fact:dm_secret_{index}")),
            FactKind::Secret,
            "npc:mira",
            &format!(
                "DM secret {index}: copper key opens drowned salt-lantern vault beneath pier."
            ),
            Some("place:hearth_room"),
            FactVisibility::DmOnly,
            (5, 100 + index as u64, 11),
        );
        dm_secret.reveal_conditions = Some("Unlock the cipher box".to_owned());
        augmented.assert_fact(dm_secret).unwrap();
    }
    augmented
        .assert_fact(make_fact(
            Some("fact:lyra_private"),
            FactKind::Secret,
            "hero:lyra",
            "Lyra privately recognized the salt-lantern crest as her sister's seal.",
            Some("place:hearth_room"),
            FactVisibility::PrivateTo(vec!["hero:lyra".to_owned()]),
            (5, 135, 12),
        ))
        .unwrap();
    augmented.upsert_dossier(EntityDossier {
        entity_id: "npc:mira".to_owned(),
        audience_tier: "dm".to_owned(),
        event_set_hash: "dm-hash".to_owned(),
        covered_fact_count: 31,
        summary: "SECRET: Mira is actually the Guildmaster's assassin.".to_owned(),
        updated_turn: 12,
    });
    augmented.add_belief(NpcBelief {
        id: "belief:mira_1".to_owned(),
        holder_id: "npc:mira".to_owned(),
        claim: "Bram is hiding the copper key inside the salt-lantern.".to_owned(),
        about_ids: vec!["hero:bram".to_owned()],
        source: BeliefSource::Witnessed("fact:turn10_whisper".to_owned()),
        confidence: BeliefConfidence::Certain,
        active: true,
        created_turn: 10,
        source_turn_seq: 10,
    });

    let cfg = MemoryEngineConfig::default();

    // 1. Late-arriving NPC Kess must NOT see Turn-10 witnessed beat, Turn-10 witnessed fact,
    //    party plan, Lyra's private clue, Mira's beliefs, or any DM secret.
    let kess_query = RetrievalQuery {
        audience: MemoryAudience::Npc("npc:kess".to_owned()),
        query_text: "salt-lantern copper key vault".to_owned(),
        query_embedding: None,
        current_place_id: Some("place:hearth_room".to_owned()),
        present_entity_ids: vec!["npc:kess".to_owned(), "npc:mira".to_owned()],
        focus_entity_ids: vec!["hero:bram".to_owned()],
        current_turn: 14,
        current_world_min: None,
    };
    let kess_base = retrieve_context(&base, &kess_query, &cfg);
    let kess_aug = retrieve_context(&augmented, &kess_query, &cfg);
    // Strict non-interference: bit-for-bit identical output despite 30+ hidden records.
    assert_eq!(kess_base, kess_aug);
    assert!(kess_aug.room_beats.is_empty());
    assert!(kess_aug.npc_beliefs.is_empty());
    assert!(
        !kess_aug
            .pinned_facts
            .iter()
            .chain(&kess_aug.room_facts)
            .chain(kess_aug.recalled_facts.iter().map(|s| &s.fact))
            .any(|fact| {
                fact.id == "fact:turn10_whisper"
                    || fact.id == "fact:party_plan"
                    || fact.id == "fact:lyra_private"
                    || fact.id.starts_with("fact:dm_secret_")
            })
    );
    assert!(
        kess_aug
            .entity_dossiers
            .iter()
            .all(|d| d.audience_tier == "public")
    );

    // 2. Mira (present at Turn 10) sees the witnessed beat, fact, and her own belief,
    //    yet still sees zero DM secrets or Lyra's private clue.
    let mira_query = RetrievalQuery {
        audience: MemoryAudience::Npc("npc:mira".to_owned()),
        ..kess_query.clone()
    };
    let mira_pack = retrieve_context(&augmented, &mira_query, &cfg);
    assert_eq!(mira_pack.room_beats.len(), 1);
    assert_eq!(mira_pack.room_beats[0].id, "beat:10");
    assert_eq!(mira_pack.npc_beliefs.len(), 1);
    assert!(
        mira_pack
            .pinned_facts
            .iter()
            .chain(&mira_pack.room_facts)
            .any(|fact| fact.id == "fact:turn10_whisper")
    );
    assert!(
        !mira_pack
            .pinned_facts
            .iter()
            .chain(&mira_pack.room_facts)
            .chain(mira_pack.recalled_facts.iter().map(|s| &s.fact))
            .any(|fact| fact.id.starts_with("fact:dm_secret_") || fact.id == "fact:lyra_private")
    );

    // 3. Paired non-interference for Public, Party, and Member(bram).
    for audience in [
        MemoryAudience::Public,
        MemoryAudience::Party,
        MemoryAudience::Member("hero:bram".to_owned()),
    ] {
        let query = RetrievalQuery {
            audience,
            ..kess_query.clone()
        };
        assert_eq!(
            retrieve_context(&base, &query, &cfg),
            retrieve_context(&augmented, &query, &cfg)
        );
    }

    // 4. RevealSecret unlocks a DM secret ONLY for the specified recipient.
    augmented
        .apply_delta(FactDelta::RevealSecret {
            fact_id: "fact:dm_secret_0".to_owned(),
            to_entity_ids: vec!["hero:bram".to_owned()],
            turn: 15,
        })
        .unwrap();
    let secret_0 = augmented.fact("fact:dm_secret_0").unwrap();
    assert!(MemoryAudience::Member("hero:bram".to_owned()).allows(secret_0));
    assert!(!MemoryAudience::Member("hero:lyra".to_owned()).allows(secret_0));
    assert!(!MemoryAudience::Npc("npc:kess".to_owned()).allows(secret_0));
    assert!(!MemoryAudience::Public.allows(secret_0));
}

#[test]
fn deterministic_rewind_rolls_back_facts_supersessions_moves_statuses_and_secrets() {
    let mut graph = InMemoryFactGraph::new();
    graph
        .apply_deltas(vec![
            FactDelta::UpsertEntity(make_entity(
                "npc:orrin_pike",
                EntityKind::Npc,
                "Orrin Pike",
                Some("place:salt_pier"),
            )),
            FactDelta::AssertFact(make_fact(
                Some("fact:price_v1"),
                FactKind::TradeOrPrice,
                "npc:orrin_pike",
                "Passage costs 3 silver.",
                Some("place:salt_pier"),
                FactVisibility::Public,
                (3, 10, 2),
            )),
            FactDelta::AssertFact(make_fact(
                Some("fact:secret_ledger"),
                FactKind::Secret,
                "npc:orrin_pike",
                "Orrin smuggles tide-glass under the floorboards.",
                Some("place:salt_pier"),
                FactVisibility::DmOnly,
                (5, 20, 3),
            )),
            FactDelta::AddBelief(NpcBelief {
                id: "belief:early".to_owned(),
                holder_id: "npc:orrin_pike".to_owned(),
                claim: "The harbor watch is bribed.".to_owned(),
                about_ids: vec![],
                source: BeliefSource::OwnSecret,
                confidence: BeliefConfidence::Certain,
                active: true,
                created_turn: 3,
                source_turn_seq: 3,
            }),
            FactDelta::RecordBeat(WitnessedBeat {
                id: "beat:3".to_owned(),
                place_id: "place:salt_pier".to_owned(),
                turn: 3,
                source_turn_seq: 3,
                speaker_id: "npc:orrin_pike".to_owned(),
                speaker_name: "Orrin Pike".to_owned(),
                text: "Three silver and not a copper less.".to_owned(),
                present_entity_ids: vec!["npc:orrin_pike".to_owned(), "hero:bram".to_owned()],
                visibility: FactVisibility::WitnessedOnly,
            }),
        ])
        .unwrap();

    // Mutate after turn 5.
    graph
        .apply_deltas(vec![
            FactDelta::SupersedeFact {
                old_fact_id: "fact:price_v1".to_owned(),
                new_fact: make_fact(
                    Some("fact:price_v2"),
                    FactKind::TradeOrPrice,
                    "npc:orrin_pike",
                    "Passage costs 10 silver after the blockade.",
                    Some("place:salt_pier"),
                    FactVisibility::Public,
                    (3, 120, 7),
                ),
                world_min: 120,
            },
            FactDelta::MoveEntity {
                entity_id: "npc:orrin_pike".to_owned(),
                place_id: "place:sea_gaol".to_owned(),
                turn: 8,
            },
            FactDelta::SetEntityStatus {
                entity_id: "npc:orrin_pike".to_owned(),
                status: EntityStatus::Dead,
                reason: "drowned in the gale".to_owned(),
                turn: 9,
                world_min: 180,
            },
            FactDelta::InvalidateBelief {
                belief_id: "belief:early".to_owned(),
            },
            FactDelta::RevealSecret {
                fact_id: "fact:secret_ledger".to_owned(),
                to_entity_ids: vec!["hero:bram".to_owned()],
                turn: 10,
            },
            FactDelta::RecordBeat(WitnessedBeat {
                id: "beat:9".to_owned(),
                place_id: "place:sea_gaol".to_owned(),
                turn: 9,
                source_turn_seq: 9,
                speaker_id: "npc:orrin_pike".to_owned(),
                speaker_name: "Orrin Pike".to_owned(),
                text: "Tell them the tide took me.".to_owned(),
                present_entity_ids: vec!["npc:orrin_pike".to_owned()],
                visibility: FactVisibility::WitnessedOnly,
            }),
        ])
        .unwrap();

    assert_eq!(
        graph.fact("fact:price_v1").unwrap().status,
        FactStatus::Superseded
    );
    assert_eq!(
        graph.entity("npc:orrin_pike").unwrap().status,
        EntityStatus::Dead
    );

    // Rewind back to turn sequence 5.
    graph.rewind_to_turn_seq(5);

    assert!(graph.fact("fact:price_v2").is_none());
    let price_v1 = graph.fact("fact:price_v1").unwrap();
    assert_eq!(price_v1.status, FactStatus::Active);
    assert_eq!(price_v1.valid_until_world_min, None);
    assert_eq!(price_v1.superseded_by, None);

    let orrin = graph.entity("npc:orrin_pike").unwrap();
    assert_eq!(orrin.status, EntityStatus::Alive);
    assert_eq!(orrin.location_id.as_deref(), Some("place:salt_pier"));

    assert_eq!(graph.beliefs_for("npc:orrin_pike").len(), 1);
    assert_eq!(
        graph.fact("fact:secret_ledger").unwrap().visibility,
        FactVisibility::DmOnly
    );
    assert_eq!(graph.beats_at_place("place:salt_pier").len(), 1);
    assert!(graph.beats_at_place("place:sea_gaol").is_empty());
}

#[test]
fn dossier_threshold_and_world_history_callbacks_work_deterministically() {
    let mut graph = InMemoryFactGraph::new();
    let mut npc = make_entity(
        "npc:orrin_pike",
        EntityKind::Npc,
        "Orrin Pike",
        Some("place:salt_pier"),
    );
    npc.faction_id = Some("faction:lantern_guild".to_owned());
    graph.upsert_entity(npc);

    for idx in 1..=11 {
        graph
            .assert_fact(make_fact(
                Some(&format!("fact:orrin_{idx}")),
                FactKind::Event,
                "npc:orrin_pike",
                &format!("Orrin logged crate shipment number {idx}."),
                Some("place:salt_pier"),
                FactVisibility::Public,
                (2, idx * 10, idx as u32),
            ))
            .unwrap();
    }
    assert!(graph.entities_needing_dossier(12).is_empty());

    graph
        .assert_fact(make_fact(
            Some("fact:orrin_12"),
            FactKind::Event,
            "npc:orrin_pike",
            "Orrin logged crate shipment number 12.",
            Some("place:salt_pier"),
            FactVisibility::Public,
            (2, 120, 12),
        ))
        .unwrap();
    assert_eq!(
        graph.entities_needing_dossier(12),
        vec!["npc:orrin_pike".to_owned()]
    );

    let hash = graph.entity_event_set_hash("npc:orrin_pike", &MemoryAudience::Party);
    graph.upsert_dossier(EntityDossier {
        entity_id: "npc:orrin_pike".to_owned(),
        audience_tier: "party".to_owned(),
        event_set_hash: hash,
        covered_fact_count: 12,
        summary: "Orrin has logged twelve crates of lantern oil.".to_owned(),
        updated_turn: 12,
    });
    assert!(graph.entities_needing_dossier(12).is_empty());

    // World history callbacks matching place, faction, or query while hiding DmOnly entries.
    graph.record_history(WorldHistoryEntry {
        id: "hist:whale_fall".to_owned(),
        era: "Age of Marrow".to_owned(),
        title: "The Leviathan Stranding".to_owned(),
        summary: "A colossal sea-beast washed ashore, forming the ribs of Salt Pier.".to_owned(),
        years_ago: Some(340),
        affected_place_ids: vec!["place:salt_pier".to_owned()],
        affected_faction_ids: vec!["faction:lantern_guild".to_owned()],
        lingering_effects: vec!["Marrow oil still seeps from the pier pilings.".to_owned()],
        hooks_into_present: vec!["The Lantern Guild guards the deepest marrow tap.".to_owned()],
        visibility: FactVisibility::Public,
        salience: 4,
    });
    graph.record_history(WorldHistoryEntry {
        id: "hist:dm_curse".to_owned(),
        era: "Age of Marrow".to_owned(),
        title: "The Sunken Pact".to_owned(),
        summary: "Secret pact hidden from players.".to_owned(),
        years_ago: Some(340),
        affected_place_ids: vec!["place:salt_pier".to_owned()],
        affected_faction_ids: vec![],
        lingering_effects: vec![],
        hooks_into_present: vec![],
        visibility: FactVisibility::DmOnly,
        salience: 5,
    });

    let pack = retrieve_context(
        &graph,
        &RetrievalQuery {
            audience: MemoryAudience::Party,
            query_text: "marrow oil pier".to_owned(),
            query_embedding: None,
            current_place_id: Some("place:salt_pier".to_owned()),
            present_entity_ids: vec!["npc:orrin_pike".to_owned()],
            focus_entity_ids: vec![],
            current_turn: 12,
            current_world_min: None,
        },
        &MemoryEngineConfig::default(),
    );
    assert_eq!(pack.history_callbacks.len(), 1);
    assert_eq!(pack.history_callbacks[0].id, "hist:whale_fall");
    assert_eq!(pack.entity_dossiers.len(), 1);
}

#[test]
fn hybrid_vector_embeddings_and_noop_provider_work_cleanly() {
    let noop = NoopEmbeddingProvider;
    assert_eq!(noop.dimensions(), 0);
    assert_eq!(noop.embed("anything").unwrap(), None);

    let embedder = FakeEmbeddingProvider::new(64);
    assert_eq!(embedder.dimensions(), 64);

    let mut graph = InMemoryFactGraph::new();
    let target_text = "Astral compass needle points toward sunken bell tower.";
    let distractor_text = "Tavern stew smells strongly of turnips and barley.";
    let mut target = make_fact(
        Some("fact:compass"),
        FactKind::Lore,
        "item:compass",
        target_text,
        Some("place:archive"),
        FactVisibility::Public,
        (2, 10, 1),
    );
    target.embedding = embedder.embed(target_text).unwrap();
    let mut distractor = make_fact(
        Some("fact:stew"),
        FactKind::Event,
        "place:inn",
        distractor_text,
        Some("place:inn"),
        FactVisibility::Public,
        (2, 50, 20),
    );
    distractor.embedding = embedder.embed(distractor_text).unwrap();

    graph.assert_fact(target).unwrap();
    graph.assert_fact(distractor).unwrap();

    // Query with zero lexical overlap (empty query_text) but matching query_embedding.
    let cfg = MemoryEngineConfig {
        embeddings_enabled: true,
        bm25_weight: 0.0,
        vector_weight: 0.9,
        recency_weight: 0.1,
        ..MemoryEngineConfig::default()
    };
    let pack = retrieve_context(
        &graph,
        &RetrievalQuery {
            audience: MemoryAudience::Party,
            query_text: String::new(),
            query_embedding: embedder.embed("sunken bell tower compass needle").unwrap(),
            current_place_id: None,
            present_entity_ids: vec![],
            focus_entity_ids: vec![],
            current_turn: 25,
            current_world_min: None,
        },
        &cfg,
    );
    assert_eq!(pack.recalled_facts.len(), 2);
    assert_eq!(pack.recalled_facts[0].fact.id, "fact:compass");
}

#[test]
fn snapshot_json_roundtrip_and_async_adapter_work_without_tokio() {
    let adapter = SyncStoreAsyncAdapter::new(InMemoryFactGraph::new());
    let fact_id = block_on_ready(adapter.apply_delta_async(FactDelta::AssertFact(make_fact(
        Some("fact:async_1"),
        FactKind::Promise,
        "hero:bram",
        "Bram promised to return the brass astrolabe before moonset.",
        Some("place:dock"),
        FactVisibility::Party,
        (4, 50, 2),
    ))))
    .unwrap()
    .unwrap();
    assert_eq!(fact_id, "fact:async_1");

    let json = block_on_ready(adapter.snapshot_json_async()).unwrap();
    let restored = InMemoryFactGraph::from_snapshot_json(&json).unwrap();
    assert_eq!(
        restored.fact("fact:async_1").unwrap().text,
        "Bram promised to return the brass astrolabe before moonset."
    );

    // Invalid JSON returns typed MemoryError without panicking.
    let err = InMemoryFactGraph::from_snapshot_json("{not valid json").unwrap_err();
    assert!(matches!(err, MemoryError::Storage { .. }));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn json_story_memory_store_persists_atomically_and_reloads() {
    use super::store::JsonStoryMemoryStore;

    let unique = format!(
        "df_knowledge_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let dir = std::env::temp_dir().join(unique);
    let file_path = dir.join("story-memory.json");

    {
        let mut store = JsonStoryMemoryStore::open(&file_path).unwrap();
        store
            .apply_delta(FactDelta::UpsertEntity(make_entity(
                "npc:orrin_pike",
                EntityKind::Npc,
                "Orrin Pike",
                Some("place:salt_pier"),
            )))
            .unwrap();
        store
            .apply_delta(FactDelta::AssertFact(make_fact(
                Some("fact:turn1"),
                FactKind::TradeOrPrice,
                "npc:orrin_pike",
                "Ferry crossing costs 3 silver.",
                Some("place:salt_pier"),
                FactVisibility::Public,
                (3, 10, 1),
            )))
            .unwrap();
        // Second write exercises atomic overwrite of an existing file on Windows/Unix.
        store
            .apply_delta(FactDelta::AssertFact(make_fact(
                Some("fact:turn2"),
                FactKind::Promise,
                "hero:bram",
                "Bram promised to bring Orrin dry lantern wicks.",
                Some("place:salt_pier"),
                FactVisibility::Party,
                (4, 25, 2),
            )))
            .unwrap();
    }

    let mut reopened = JsonStoryMemoryStore::open(&file_path).unwrap();
    assert!(reopened.entity("Orrin Pike").unwrap().is_some());
    assert_eq!(reopened.active_facts_at(30).unwrap().len(), 2);

    reopened.rewind_to_turn_seq(1).unwrap();
    let reopened_after_rewind = JsonStoryMemoryStore::open(&file_path).unwrap();
    assert_eq!(reopened_after_rewind.active_facts_at(30).unwrap().len(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn two_hundred_turn_long_horizon_recall_and_latency_stays_fast_and_accurate() {
    let mut graph = InMemoryFactGraph::new();
    for room in 0..12 {
        graph.upsert_entity(make_entity(
            &format!("place:room_{room}"),
            EntityKind::Place,
            &format!("District {room}"),
            None,
        ));
    }
    for idx in 0..15 {
        graph.upsert_entity(make_entity(
            &format!("npc:cast_{idx}"),
            EntityKind::Npc,
            &format!("Citizen {idx}"),
            Some(&format!("place:room_{}", idx % 12)),
        ));
    }

    // Plant distinctive Turn-2 facts that must still be recalled at Turn 200.
    graph
        .assert_fact(make_fact(
            Some("fact:turn2_ferry_price"),
            FactKind::TradeOrPrice,
            "npc:cast_0",
            "The obsidian ferryman charges exactly 3 silver and one driftwood token for passage.",
            Some("place:room_0"),
            FactVisibility::Public,
            (3, 20, 2),
        ))
        .unwrap();
    graph
        .assert_fact(make_fact(
            Some("fact:turn2_oath"),
            FactKind::Promise,
            "npc:cast_1",
            "Bram swore an iron oath to return the coral signet ring to Citizen 1.",
            Some("place:room_1"),
            FactVisibility::Party,
            (4, 22, 2),
        ))
        .unwrap();
    graph
        .assert_fact(make_fact(
            Some("fact:turn3_lore"),
            FactKind::Lore,
            "place:room_2",
            "Whenever the Sunken Bell tolls at midnight, shadow-moths swarm the lighthouse glass.",
            Some("place:room_2"),
            FactVisibility::Public,
            (3, 35, 3),
        ))
        .unwrap();

    // Populate 200 turns * 6 facts/turn = 1,200 historical facts plus 200 room beats.
    for turn in 4..=200 {
        let place = format!("place:room_{}", turn % 12);
        let npc = format!("npc:cast_{}", turn % 15);
        for slot in 0_u32..6 {
            let district = turn % 12;
            let text =
                format!("Turn {turn} slot {slot}: merchants hauled crates in district {district}.");
            graph
                .assert_fact(make_fact(
                    None,
                    FactKind::Event,
                    &npc,
                    &text,
                    Some(&place),
                    FactVisibility::Public,
                    (2, u64::from(turn) * 10 + u64::from(slot), turn),
                ))
                .unwrap();
        }
        graph.record_beat(WitnessedBeat {
            id: format!("beat:{turn}"),
            place_id: place,
            turn,
            source_turn_seq: u64::from(turn),
            speaker_id: npc.clone(),
            speaker_name: npc,
            text: format!("Routine harbor chatter on turn {turn}."),
            present_entity_ids: vec!["hero:bram".to_owned()],
            visibility: FactVisibility::WitnessedOnly,
        });
    }

    let cfg = MemoryEngineConfig::default();
    let query = RetrievalQuery {
        audience: MemoryAudience::Member("hero:bram".to_owned()),
        query_text: "obsidian ferryman driftwood token passage and Sunken Bell midnight".to_owned(),
        query_embedding: None,
        current_place_id: Some("place:room_11".to_owned()),
        present_entity_ids: vec!["npc:cast_11".to_owned()],
        focus_entity_ids: vec![],
        current_turn: 200,
        current_world_min: None,
    };

    let pack = retrieve_context(&graph, &query, &cfg);
    assert!(pack.total_chars <= cfg.max_context_chars);

    let all_ids: Vec<&str> = pack
        .pinned_facts
        .iter()
        .chain(&pack.room_facts)
        .chain(pack.recalled_facts.iter().map(|scored| &scored.fact))
        .map(|fact| fact.id.as_str())
        .collect();

    assert!(
        all_ids.contains(&"fact:turn2_ferry_price"),
        "expected Turn-2 ferry price to be recalled at Turn 200; got {all_ids:?}"
    );
    assert!(
        all_ids.contains(&"fact:turn2_oath"),
        "expected Turn-2 open promise to remain pinned at Turn 200; got {all_ids:?}"
    );
    assert!(
        all_ids.contains(&"fact:turn3_lore"),
        "expected Turn-3 Sunken Bell lore to be recalled at Turn 200; got {all_ids:?}"
    );

    #[cfg(not(target_arch = "wasm32"))]
    {
        let iterations = 50_u32;
        let start = std::time::Instant::now();
        for _ in 0..iterations {
            let result = retrieve_context(&graph, &query, &cfg);
            assert!(!result.recalled_facts.is_empty());
        }
        let elapsed = start.elapsed();
        let avg_us = elapsed.as_micros() / u128::from(iterations);
        let avg_ms = avg_us as f64 / 1000.0;
        eprintln!(
            "200-turn recall (~1,203 facts): avg={avg_us}us ({avg_ms:.3}ms) over {iterations} runs"
        );
        // Generous upper guard even in unoptimized debug builds (< 50 ms per query).
        assert!(
            avg_us < 50_000,
            "retrieval took too long in debug build: {avg_us}us"
        );
    }
}

fn block_on_ready<F: Future>(future: F) -> F::Output {
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    let mut pinned = Box::pin(future);
    match Pin::as_mut(&mut pinned).poll(&mut cx) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("SyncStoreAsyncAdapter future must resolve immediately"),
    }
}
