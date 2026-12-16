use std::collections::HashSet;

use tokio_postgres::Row;

use df_knowledge::memory::{CanonicalFact, MemoryAudience, RetrievalQuery};

use super::projections::{
    FACT_SOURCE, bitemporal_event_columns, bitemporal_fact_from_row, bitemporal_fts_sql,
    bitemporal_scope_clause, bitemporal_vector_sql, canonical_fact_to_new_event,
    fact_visibility_to_columns,
};
use super::sql::{Params, configure_hnsw_search, limit_of, optional_vector_literal, or_query};
use super::store::StoryMemoryDb;
use super::types::{Inserted, StoryMemoryError, Visibility, database, normalised_entities};

fn extend_unique_facts(
    rows: &[Row],
    seen: &mut HashSet<String>,
    collected: &mut Vec<CanonicalFact>,
) -> Result<(), StoryMemoryError> {
    for row in rows {
        let fact = bitemporal_fact_from_row(row)?;
        if seen.insert(fact.id.clone()) {
            collected.push(fact);
        }
    }
    Ok(())
}

impl StoryMemoryDb {
    pub(super) async fn insert_bitemporal_fact(
        &self,
        run_id: &str,
        fact: &CanonicalFact,
        embedding_model: &str,
    ) -> Result<Inserted, StoryMemoryError> {
        let new_event = canonical_fact_to_new_event(run_id, fact);
        let (_, _, witness_entity_ids) =
            fact_visibility_to_columns(&fact.visibility, &fact.witness_ids);
        let is_private = new_event.visibility == Visibility::Private;
        if new_event.text.trim().is_empty()
            || new_event.run_id.is_empty()
            || new_event.natural_key.is_empty()
            || is_private != new_event.private_to.is_some()
        {
            return Err(StoryMemoryError::Invalid("bitemporal fact fields"));
        }
        let valid_from = i64::try_from(fact.valid_from_world_min).unwrap_or(i64::MAX);
        let valid_until = fact
            .valid_until_world_min
            .map(|value| i64::try_from(value).unwrap_or(i64::MAX));
        let salience = i16::from(fact.salience.clamp(1, 5));
        let fact_kind = fact.kind.key();
        let embedding_literal = optional_vector_literal(self.vector, fact.embedding.as_deref())?;

        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot.client_mut()?;
            let transaction = client.transaction().await.map_err(database)?;
            let entities = normalised_entities(&new_event.entities);
            let row = transaction
                .query_opt(
                    "INSERT INTO df_story.story_memory \
                     (run_id, natural_key, source, source_epoch, source_seq, game_revision, kind, \
                      visibility, private_to, body, body_digest, scene, npc_ids, hero_ids, \
                      place_ids, item_ids, rebuildable, supersedes_id, \
                      witness_entity_ids, valid_from_world_min, valid_until_world_min, salience, \
                      fact_kind, reveal_conditions) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, \
                             sha256(convert_to($10, 'UTF8')), $11, $12, $13, $14, $15, $16, $17, \
                             $18, $19, $20, $21, $22, $23) \
                     ON CONFLICT (run_id, natural_key) DO NOTHING RETURNING event_id",
                    &[
                        &new_event.run_id,
                        &new_event.natural_key,
                        &new_event.source,
                        &new_event.source_epoch,
                        &new_event.source_seq,
                        &new_event.game_revision,
                        &new_event.kind.label(),
                        &new_event.visibility.label(),
                        &new_event.private_to,
                        &new_event.text,
                        &new_event.scene,
                        &entities.npc,
                        &entities.hero,
                        &entities.place,
                        &entities.item,
                        &new_event.rebuildable,
                        &new_event.supersedes,
                        &witness_entity_ids,
                        &valid_from,
                        &valid_until,
                        &salience,
                        &fact_kind,
                        &fact.reveal_conditions,
                    ],
                )
                .await
                .map_err(database)?;

            let inserted = match row {
                Some(row) => Inserted {
                    event_id: row.try_get(0).map_err(database)?,
                    created: true,
                },
                None => {
                    let existing = transaction
                        .query_one(
                            "SELECT event_id FROM df_story.story_memory \
                             WHERE run_id = $1 AND natural_key = $2",
                            &[&new_event.run_id, &new_event.natural_key],
                        )
                        .await
                        .map_err(database)?;
                    Inserted {
                        event_id: existing.try_get(0).map_err(database)?,
                        created: false,
                    }
                }
            };

            if let Some(literal) = &embedding_literal {
                transaction
                    .execute(
                        "UPDATE df_story.story_memory SET embedding = $3::text::vector, \
                         embedding_model = $4, embedded_at = clock_timestamp() \
                         WHERE run_id = $1 AND event_id = $2 \
                         AND retired_reason IS DISTINCT FROM 'erased'",
                        &[&run_id, &inserted.event_id, literal, &embedding_model],
                    )
                    .await
                    .map_err(database)?;
            }

            transaction.commit().await.map_err(database)?;
            Ok(inserted)
        })
        .await
    }

    pub(super) async fn supersede_bitemporal_fact(
        &self,
        run_id: &str,
        old_fact_id: &str,
        new_fact: &CanonicalFact,
        world_min: u64,
        embedding_model: &str,
    ) -> Result<Inserted, StoryMemoryError> {
        let inserted = self
            .insert_bitemporal_fact(run_id, new_fact, embedding_model)
            .await?;
        let until_i64 = i64::try_from(world_min).unwrap_or(i64::MAX);
        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot.client_mut()?;
            let transaction = client.transaction().await.map_err(database)?;
            let old_row = transaction
                .query_opt(
                    "SELECT event_id FROM df_story.story_memory \
                     WHERE run_id = $1 AND natural_key = $2",
                    &[&run_id, &old_fact_id],
                )
                .await
                .map_err(database)?;
            if let Some(row) = old_row {
                let old_id: i64 = row.try_get(0).map_err(database)?;
                if old_id != inserted.event_id {
                    transaction
                        .execute(
                            "UPDATE df_story.story_memory \
                             SET status = 'superseded', superseded_by = $3, \
                                 valid_until_world_min = $4 \
                             WHERE run_id = $1 AND event_id = $2 AND status = 'active'",
                            &[&run_id, &old_id, &inserted.event_id, &until_i64],
                        )
                        .await
                        .map_err(database)?;
                    transaction
                        .execute(
                            "UPDATE df_story.story_memory SET supersedes_id = $2 \
                             WHERE run_id = $1 AND event_id = $3 AND supersedes_id IS NULL",
                            &[&run_id, &old_id, &inserted.event_id],
                        )
                        .await
                        .map_err(database)?;
                }
            }
            transaction.commit().await.map_err(database)?;
            Ok(inserted)
        })
        .await
    }

    pub(super) async fn resolve_bitemporal_fact(
        &self,
        run_id: &str,
        fact_id: &str,
        world_min: u64,
    ) -> Result<bool, StoryMemoryError> {
        let until_i64 = i64::try_from(world_min).unwrap_or(i64::MAX);
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            let updated = client
                .execute(
                    "UPDATE df_story.story_memory \
                     SET status = 'superseded', retired_reason = 'resolved', \
                         valid_until_world_min = $3 \
                     WHERE run_id = $1 AND natural_key = $2 AND status = 'active'",
                    &[&run_id, &fact_id, &until_i64],
                )
                .await
                .map_err(database)?;
            Ok(updated == 1)
        })
        .await
    }

    pub(super) async fn reveal_bitemporal_secret(
        &self,
        run_id: &str,
        old_fact_id: &str,
        updated_fact: &CanonicalFact,
        turn: u32,
        embedding_model: &str,
    ) -> Result<(), StoryMemoryError> {
        let mut revealed = updated_fact.clone();
        revealed.id = format!("{old_fact_id}::revealed::{turn}");
        let _ = self
            .supersede_bitemporal_fact(
                run_id,
                old_fact_id,
                &revealed,
                updated_fact.valid_from_world_min,
                embedding_model,
            )
            .await?;
        Ok(())
    }

    pub(super) async fn rewind_facts_to_turn_seq(
        &self,
        run_id: &str,
        max_seq: u64,
    ) -> Result<u64, StoryMemoryError> {
        let seq_i64 = i64::try_from(max_seq).unwrap_or(i64::MAX);
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            client
                .execute(
                    "UPDATE df_story.story_memory \
                     SET status = 'superseded', retired_reason = 'rewound' \
                     WHERE run_id = $1 AND source = $2 AND source_seq > $3 \
                       AND status = 'active'",
                    &[&run_id, &FACT_SOURCE, &seq_i64],
                )
                .await
                .map_err(database)
        })
        .await
    }

    pub(super) async fn query_active_facts_at(
        &self,
        run_id: &str,
        audience: &MemoryAudience,
        world_min: u64,
    ) -> Result<Vec<CanonicalFact>, StoryMemoryError> {
        self.bounded(async {
            let slot = self.lock().await?;
            let client = slot.client()?;
            let mut params = Params::default();
            let scope = bitemporal_scope_clause(run_id, audience, Some(world_min), &mut params);
            let sql = format!(
                "SELECT {} FROM df_story.story_memory m WHERE {scope} \
                 ORDER BY m.valid_from_world_min ASC, m.event_id ASC",
                bitemporal_event_columns(self.vector),
            );
            let rows = client.query(&sql, &params.refs()).await.map_err(database)?;
            rows.iter().map(bitemporal_fact_from_row).collect()
        })
        .await
    }

    pub(super) async fn search_bitemporal_facts(
        &self,
        run_id: &str,
        query: &RetrievalQuery,
        embedding_model: &str,
        limit: usize,
    ) -> Result<Vec<CanonicalFact>, StoryMemoryError> {
        let words = or_query(&query.query_text);
        let query_vector = optional_vector_literal(self.vector, query.query_embedding.as_deref())?;

        self.bounded(async {
            let mut slot = self.lock().await?;
            let client = slot.client_mut()?;
            let mut seen = HashSet::new();
            let mut collected = Vec::new();

            if let Some(literal) = query_vector {
                let transaction = client.transaction().await.map_err(database)?;
                configure_hnsw_search(&transaction).await?;

                let mut params = Params::default();
                let sql = bitemporal_vector_sql(
                    run_id,
                    &query.audience,
                    query.current_world_min,
                    embedding_model,
                    literal,
                    limit,
                    &mut params,
                );
                let rows = transaction
                    .query(&sql, &params.refs())
                    .await
                    .map_err(database)?;
                transaction.commit().await.map_err(database)?;
                extend_unique_facts(&rows, &mut seen, &mut collected)?;
            }

            if !words.is_empty() {
                let mut params = Params::default();
                let sql = bitemporal_fts_sql(
                    run_id,
                    &query.audience,
                    query.current_world_min,
                    words,
                    limit,
                    self.vector,
                    &mut params,
                );
                let rows = client.query(&sql, &params.refs()).await.map_err(database)?;
                extend_unique_facts(&rows, &mut seen, &mut collected)?;
            }

            let mut anchor_params = Params::default();
            let scope = bitemporal_scope_clause(
                run_id,
                &query.audience,
                query.current_world_min,
                &mut anchor_params,
            );
            let anchor_sql = format!(
                "SELECT {} FROM df_story.story_memory m WHERE {scope} \
                 ORDER BY m.salience DESC, m.valid_from_world_min DESC, m.event_id DESC \
                 LIMIT {}",
                bitemporal_event_columns(self.vector),
                limit_of(limit),
            );
            let rows = client
                .query(&anchor_sql, &anchor_params.refs())
                .await
                .map_err(database)?;
            extend_unique_facts(&rows, &mut seen, &mut collected)?;

            Ok(collected)
        })
        .await
    }
}
