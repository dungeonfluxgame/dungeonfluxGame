use df_knowledge::memory::{
    AsyncStoryMemoryStore, CanonicalFact, EntityDossier, FactKind, FactStatus, FactVisibility,
    MemoryAudience, compute_fact_digest,
};

use super::projections::{
    BitemporalRowMeta, DEFAULT_EMBEDDING_MODEL, PRIVATE_TO_DM_ONLY, PRIVATE_TO_MULTI,
    PRIVATE_TO_WITNESSED, bitemporal_fts_sql, bitemporal_vector_sql, canonical_fact_to_new_event,
    clean_witness_ids, columns_to_fact_visibility, dossier_to_row, fact_visibility_to_columns,
    memory_audience_sql_clause, row_to_dossier, stored_event_to_canonical_fact,
};
use super::sql::{Params, or_query};
use super::{BITEMPORAL_MIGRATION, *};

#[test]
fn a_query_keeps_only_words_so_player_text_cannot_shape_the_search() {
    assert_eq!(
        or_query("Marek's toll -- \"harbour\" OR drop;table"),
        "marek or toll or harbour or or or drop or table"
    );
    assert_eq!(or_query("  !! ?? "), "");
    assert_eq!(or_query("a b"), "");
}

#[test]
fn audiences_allow_exactly_what_they_should() {
    use Visibility::*;
    let hero = Audience::Member("brynn".to_owned());
    assert!(Audience::Public.allows(Public, None));
    assert!(!Audience::Public.allows(Party, None));
    assert!(!Audience::Public.allows(Private, Some("brynn")));
    assert!(Audience::Party.allows(Party, None));
    assert!(!Audience::Party.allows(Private, Some("brynn")));
    assert!(hero.allows(Private, Some("brynn")));
    assert!(!hero.allows(Private, Some("tobin")));
    assert!(hero.allows(Party, None));
    assert_eq!(Audience::parse("member:brynn"), Some(hero));
    assert_eq!(Audience::parse("member:"), None);
}

#[test]
fn entities_are_trimmed_lowercased_deduplicated_and_bounded() {
    let entities = Entities {
        npc: vec![" Marek ".to_owned(), "marek".to_owned(), String::new()],
        hero: (0..40).map(|n| format!("h{n}")).collect(),
        ..Entities::default()
    }
    .normalised();
    assert_eq!(entities.npc, vec!["marek".to_owned()]);
    assert_eq!(entities.hero.len(), MAXIMUM_ENTITIES_PER_KIND);
}

#[test]
fn a_vector_literal_needs_the_exact_width_and_finite_values() {
    assert!(vector_literal(&[0.0; 3]).is_err());
    let mut vector = vec![0.5_f32; EMBEDDING_DIMENSIONS];
    assert!(vector_literal(&vector).unwrap().starts_with("[0.5,0.5"));
    vector[3] = f32::NAN;
    assert!(vector_literal(&vector).is_err());
}

#[test]
fn bitemporal_migration_sql_is_included_and_idempotent() {
    for required in [
        "ALTER TABLE df_story.story_memory",
        "ADD COLUMN IF NOT EXISTS witness_entity_ids TEXT[] NOT NULL DEFAULT '{}'",
        "ADD COLUMN IF NOT EXISTS valid_from_world_min BIGINT NOT NULL DEFAULT 0",
        "ADD COLUMN IF NOT EXISTS valid_until_world_min BIGINT",
        "ADD COLUMN IF NOT EXISTS salience SMALLINT NOT NULL DEFAULT 3",
        "CHECK (salience BETWEEN 1 AND 5)",
        "ADD COLUMN IF NOT EXISTS fact_kind TEXT",
        "ADD COLUMN IF NOT EXISTS reveal_conditions TEXT",
        "CREATE INDEX IF NOT EXISTS story_memory_witness_idx",
        "USING gin (witness_entity_ids)",
        "CREATE INDEX IF NOT EXISTS story_memory_active_world_idx",
        "(run_id, valid_from_world_min DESC)",
        "WHERE status = 'active' AND valid_until_world_min IS NULL",
    ] {
        assert!(
            BITEMPORAL_MIGRATION.contains(required),
            "missing expected SQL fragment: {required}"
        );
    }
}

#[test]
fn canonical_fact_roundtrips_through_new_event_and_stored_event() {
    for kind in FactKind::ALL {
        let fact = CanonicalFact {
            id: format!("fact:{}", kind.key()),
            kind,
            status: FactStatus::Active,
            text: format!("Canonical {} truth at Salt Pier.", kind.key()),
            subject_id: "npc:orrin_pike".to_owned(),
            related_ids: vec!["hero:brynn".to_owned(), "item:brass_key".to_owned()],
            place_id: Some("place:salt_pier".to_owned()),
            witness_ids: vec!["npc:orrin_pike".to_owned(), "hero:brynn".to_owned()],
            visibility: FactVisibility::WitnessedOnly,
            salience: 4,
            valid_from_world_min: 120,
            valid_until_world_min: None,
            created_turn: 7,
            superseded_by: None,
            source_turn_seq: 19,
            reveal_conditions: (kind == FactKind::Secret)
                .then(|| "Inspect the harbor ledger".to_owned()),
            body_digest: compute_fact_digest(
                kind,
                "npc:orrin_pike",
                &format!("Canonical {} truth at Salt Pier.", kind.key()),
                Some("place:salt_pier"),
            ),
            embedding: None,
        };

        let new_event = canonical_fact_to_new_event("run-1", &fact);
        assert_eq!(new_event.visibility, Visibility::Private);
        assert_eq!(new_event.private_to.as_deref(), Some(PRIVATE_TO_WITNESSED));
        assert_eq!(new_event.scene.as_deref(), Some("place:salt_pier"));
        assert_eq!(new_event.source_seq, Some(19));
        assert_eq!(new_event.game_revision, Some(7));

        let (_, _, witness_entity_ids) =
            fact_visibility_to_columns(&fact.visibility, &fact.witness_ids);
        let stored = StoredEvent {
            event_id: 42,
            run_id: new_event.run_id.clone(),
            natural_key: new_event.natural_key.clone(),
            source: new_event.source.clone(),
            game_revision: new_event.game_revision,
            created_ms: 1_000,
            kind: new_event.kind,
            visibility: new_event.visibility,
            private_to: new_event.private_to.clone(),
            text: new_event.text.clone(),
            scene: new_event.scene.clone(),
            entities: new_event.entities.clone(),
            rebuildable: new_event.rebuildable,
            status: Status::Active,
            supersedes_id: None,
            superseded_by: None,
            retired_reason: None,
            embedding_model: None,
            embedded: false,
        };
        let meta = BitemporalRowMeta {
            source_seq: new_event.source_seq,
            witness_entity_ids,
            valid_from_world_min: 120,
            valid_until_world_min: None,
            salience: 4,
            fact_kind: Some(kind.key().to_owned()),
            reveal_conditions: fact.reveal_conditions.clone(),
            superseded_by_key: None,
        };

        let restored = stored_event_to_canonical_fact(&stored, &meta);
        assert_eq!(restored.id, fact.id);
        assert_eq!(restored.kind, fact.kind);
        assert_eq!(restored.status, FactStatus::Active);
        assert_eq!(restored.subject_id, "npc:orrin_pike");
        assert_eq!(restored.place_id.as_deref(), Some("place:salt_pier"));
        assert_eq!(restored.visibility, FactVisibility::WitnessedOnly);
        assert_eq!(restored.witness_ids, fact.witness_ids);
        assert_eq!(restored.salience, 4);
        assert_eq!(restored.valid_from_world_min, 120);
        assert_eq!(restored.created_turn, 7);
        assert_eq!(restored.source_turn_seq, 19);
        assert_eq!(restored.reveal_conditions, fact.reveal_conditions);
    }
}

#[test]
fn visibility_column_mapping_preserves_dm_only_isolation_and_0003_constraints() {
    let cases = [
        (
            FactVisibility::Public,
            vec!["npc:mira".to_owned()],
            Visibility::Public,
            None,
            vec!["npc:mira".to_owned()],
        ),
        (
            FactVisibility::Party,
            vec!["hero:brynn".to_owned()],
            Visibility::Party,
            None,
            vec!["hero:brynn".to_owned()],
        ),
        (
            FactVisibility::WitnessedOnly,
            vec![" NPC:Mira ".to_owned(), "npc:mira".to_owned()],
            Visibility::Private,
            Some(PRIVATE_TO_WITNESSED.to_owned()),
            vec!["npc:mira".to_owned()],
        ),
        (
            FactVisibility::PrivateTo(vec!["Hero:Brynn".to_owned()]),
            vec![],
            Visibility::Private,
            Some("hero:brynn".to_owned()),
            vec!["hero:brynn".to_owned()],
        ),
        (
            FactVisibility::PrivateTo(vec!["hero:brynn".to_owned(), "npc:orrin".to_owned()]),
            vec![],
            Visibility::Private,
            Some(PRIVATE_TO_MULTI.to_owned()),
            vec!["hero:brynn".to_owned(), "npc:orrin".to_owned()],
        ),
        (
            FactVisibility::DmOnly,
            vec!["npc:mira".to_owned()],
            Visibility::Private,
            Some(PRIVATE_TO_DM_ONLY.to_owned()),
            Vec::new(),
        ),
    ];

    for (input_vis, witnesses, exp_vis, exp_private_to, exp_witnesses) in cases {
        let (vis, private_to, stored_witnesses) =
            fact_visibility_to_columns(&input_vis, &witnesses);
        assert_eq!(vis, exp_vis);
        assert_eq!(private_to, exp_private_to);
        assert_eq!(stored_witnesses, exp_witnesses);
        // Matches 0003_story_memory.sql CHECK ((visibility = 'private') = (private_to IS NOT NULL)).
        assert_eq!(vis == Visibility::Private, private_to.is_some());

        let roundtrip = columns_to_fact_visibility(vis, private_to.as_deref(), &stored_witnesses);
        let expected_roundtrip = match input_vis {
            FactVisibility::PrivateTo(list) => FactVisibility::PrivateTo(clean_witness_ids(&list)),
            other => other,
        };
        assert_eq!(roundtrip, expected_roundtrip);
    }
}

#[test]
fn sql_audience_and_npc_witness_clauses_enforce_pre_ranking_non_leak() {
    let mut dm_params = Params::default();
    assert_eq!(
        memory_audience_sql_clause(&MemoryAudience::Dm, &mut dm_params),
        "TRUE"
    );

    let mut pub_params = Params::default();
    let pub_clause = memory_audience_sql_clause(&MemoryAudience::Public, &mut pub_params);
    assert_eq!(pub_clause, "m.visibility = 'public'");

    let mut party_params = Params::default();
    let party_clause = memory_audience_sql_clause(&MemoryAudience::Party, &mut party_params);
    assert_eq!(party_clause, "m.visibility IN ('public', 'party')");

    let mut npc_params = Params::default();
    let npc_clause = memory_audience_sql_clause(
        &MemoryAudience::Npc("NPC:Orrin_Pike".to_owned()),
        &mut npc_params,
    );
    assert!(npc_clause.contains("m.visibility = 'public'"));
    assert!(npc_clause.contains("$1::text = ANY(m.witness_entity_ids)"));
    assert!(npc_clause.contains("m.private_to IS DISTINCT FROM '__dm_only__'"));
    assert!(
        !npc_clause.contains("'party'"),
        "NPC SQL filter must never admit party-only facts"
    );
    assert_eq!(npc_params.values.len(), 1);

    let mut fts_params = Params::default();
    let fts_sql = bitemporal_fts_sql(
        "run-9",
        &MemoryAudience::Npc("npc:orrin".to_owned()),
        None,
        "harbor or toll".to_owned(),
        16,
        false,
        &mut fts_params,
    );
    let where_pos = fts_sql.find("WHERE ").expect("WHERE clause");
    let witness_pos = fts_sql
        .find("ANY(m.witness_entity_ids)")
        .expect("witness pre-filter");
    let rank_pos = fts_sql
        .find("ORDER BY ts_rank_cd")
        .expect("FTS ranking clause");
    assert!(where_pos < witness_pos && witness_pos < rank_pos);

    let mut vec_params = Params::default();
    let vec_sql = bitemporal_vector_sql(
        "run-9",
        &MemoryAudience::Npc("npc:orrin".to_owned()),
        Some(240),
        DEFAULT_EMBEDDING_MODEL,
        "[0.1]".to_owned(),
        16,
        &mut vec_params,
    );
    let inner_where = vec_sql.find("WHERE ").expect("inner WHERE");
    let inner_witness = vec_sql
        .find("ANY(m.witness_entity_ids)")
        .expect("inner witness pre-filter");
    let inner_world_bound = vec_sql
        .find("m.valid_from_world_min <=")
        .expect("bitemporal time-travel filter");
    let inner_order = vec_sql
        .find("ORDER BY m.embedding <=>")
        .expect("pgvector nearest-neighbor sort");
    assert!(inner_where < inner_witness);
    assert!(inner_witness < inner_world_bound);
    assert!(inner_world_bound < inner_order);
}

#[test]
fn dossier_mapping_and_async_store_trait_bound_hold() {
    fn assert_async_store<T: AsyncStoryMemoryStore>() {}
    assert_async_store::<PostgresStoryMemoryAdapter>();

    let public_dossier = EntityDossier {
        entity_id: " NPC:Orrin ".to_owned(),
        audience_tier: "public".to_owned(),
        event_set_hash: "short-hash".to_owned(),
        covered_fact_count: 3,
        summary: "Harbor master of Salt Pier.".to_owned(),
        updated_turn: 4,
    };
    let row = dossier_to_row(&public_dossier).expect("public dossier maps to row");
    assert_eq!(row.entity_id, "npc:orrin");
    assert_eq!(row.audience, "public");
    assert_eq!(row.event_set_hash.len(), 64);
    assert_eq!(row.summary, "Harbor master of Salt Pier.");
    let restored = row_to_dossier(row);
    assert_eq!(restored.entity_id, "npc:orrin");
    assert_eq!(restored.audience_tier, "public");

    let dm_dossier = EntityDossier {
        audience_tier: "dm".to_owned(),
        ..public_dossier
    };
    assert!(
        dossier_to_row(&dm_dossier).is_none(),
        "dm-only dossiers stay out of 0003 public/party entity_dossiers table"
    );
}
