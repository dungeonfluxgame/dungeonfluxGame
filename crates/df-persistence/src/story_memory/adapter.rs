use std::fmt;
use std::sync::Arc;

use tokio::sync::RwLock;

use df_knowledge::memory::{
    AsyncStoryMemoryStore, CanonicalFact, ContextPack, EntityCard, EntityDossier, EntityId,
    FactDelta, FactId, InMemoryFactGraph, MemoryAudience, MemoryEngineConfig, MemoryError,
    MemoryFuture, NewFact, RetrievalQuery, normalize_entity_id, retrieve_context,
};

use super::projections::{
    DEFAULT_EMBEDDING_MODEL, dossier_to_row, map_story_memory_error, row_to_dossier,
};
use super::store::StoryMemoryDb;
use super::types::MAXIMUM_QUERY_EVENTS;

/// Swappable PostgreSQL adapter implementing [`AsyncStoryMemoryStore`] over `df_story`.
///
/// Wraps an [`Arc<StoryMemoryDb>`] scoped to a single `run_id` and enforces audience and witness
/// pre-filtering in SQL before any pgvector or full-text ranking runs.
pub struct PostgresStoryMemoryAdapter {
    db: Arc<StoryMemoryDb>,
    run_id: String,
    embedding_model: String,
    graph: RwLock<InMemoryFactGraph>,
}

impl fmt::Debug for PostgresStoryMemoryAdapter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PostgresStoryMemoryAdapter")
            .field("run_id", &self.run_id)
            .field("embedding_model", &self.embedding_model)
            .finish_non_exhaustive()
    }
}

impl PostgresStoryMemoryAdapter {
    /// Creates an adapter bound to `run_id` using the default embedding model.
    #[must_use]
    pub fn new(db: Arc<StoryMemoryDb>, run_id: impl Into<String>) -> Self {
        Self::with_embedding_model(db, run_id, DEFAULT_EMBEDDING_MODEL)
    }

    /// Creates an adapter bound to `run_id` with an explicit embedding model identifier.
    #[must_use]
    pub fn with_embedding_model(
        db: Arc<StoryMemoryDb>,
        run_id: impl Into<String>,
        embedding_model: impl Into<String>,
    ) -> Self {
        Self {
            db,
            run_id: run_id.into(),
            embedding_model: embedding_model.into(),
            graph: RwLock::new(InMemoryFactGraph::new()),
        }
    }

    #[must_use]
    pub fn db(&self) -> &Arc<StoryMemoryDb> {
        &self.db
    }

    #[must_use]
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    #[must_use]
    pub fn embedding_model(&self) -> &str {
        &self.embedding_model
    }

    async fn apply_one_delta(&self, delta: FactDelta) -> Result<Option<FactId>, MemoryError> {
        enum PersistOp {
            None,
            Insert(Box<CanonicalFact>),
            Supersede {
                old_id: FactId,
                new_fact: Box<CanonicalFact>,
                world_min: u64,
            },
            Resolve {
                fact_id: FactId,
                world_min: u64,
                note: Option<Box<CanonicalFact>>,
            },
            Reveal {
                fact_id: FactId,
                updated: Box<CanonicalFact>,
                turn: u32,
            },
        }

        let mut graph = self.graph.write().await;
        if !matches!(
            delta,
            FactDelta::AssertFact(_)
                | FactDelta::SupersedeFact { .. }
                | FactDelta::ResolveFact { .. }
                | FactDelta::SetEntityStatus { .. }
                | FactDelta::RevealSecret { .. }
        ) {
            return graph.apply_delta(delta);
        }

        let mut staged = graph.clone();
        let (created_id, persist_op) = match delta {
            FactDelta::AssertFact(new_fact) => {
                let id = staged.apply_delta(FactDelta::AssertFact(new_fact))?;
                let op = id
                    .as_deref()
                    .and_then(|fact_id| staged.fact(fact_id).cloned())
                    .map_or(PersistOp::None, |fact| PersistOp::Insert(Box::new(fact)));
                (id, op)
            }
            FactDelta::SupersedeFact {
                old_fact_id,
                new_fact,
                world_min,
            } => {
                let id = staged.apply_delta(FactDelta::SupersedeFact {
                    old_fact_id: old_fact_id.clone(),
                    new_fact,
                    world_min,
                })?;
                let op = id
                    .as_deref()
                    .and_then(|fact_id| staged.fact(fact_id).cloned())
                    .map_or(PersistOp::None, |fact| PersistOp::Supersede {
                        old_id: old_fact_id,
                        new_fact: Box::new(fact),
                        world_min,
                    });
                (id, op)
            }
            FactDelta::ResolveFact {
                fact_id,
                world_min,
                resolution_note,
            } => {
                let note_id = staged.apply_delta(FactDelta::ResolveFact {
                    fact_id: fact_id.clone(),
                    world_min,
                    resolution_note,
                })?;
                let note = note_id
                    .as_deref()
                    .and_then(|id| staged.fact(id).cloned())
                    .map(Box::new);
                (
                    note_id,
                    PersistOp::Resolve {
                        fact_id,
                        world_min,
                        note,
                    },
                )
            }
            FactDelta::SetEntityStatus {
                entity_id,
                status,
                reason,
                turn,
                world_min,
            } => {
                let id = staged.apply_delta(FactDelta::SetEntityStatus {
                    entity_id,
                    status,
                    reason,
                    turn,
                    world_min,
                })?;
                let op = id
                    .as_deref()
                    .and_then(|fact_id| staged.fact(fact_id).cloned())
                    .map_or(PersistOp::None, |fact| PersistOp::Insert(Box::new(fact)));
                (id, op)
            }
            FactDelta::RevealSecret {
                fact_id,
                to_entity_ids,
                turn,
            } => {
                let id = staged.apply_delta(FactDelta::RevealSecret {
                    fact_id: fact_id.clone(),
                    to_entity_ids,
                    turn,
                })?;
                let op = staged
                    .fact(&fact_id)
                    .cloned()
                    .map_or(PersistOp::None, |updated| PersistOp::Reveal {
                        fact_id,
                        updated: Box::new(updated),
                        turn,
                    });
                (id, op)
            }
            other => {
                let id = staged.apply_delta(other)?;
                (id, PersistOp::None)
            }
        };

        match persist_op {
            PersistOp::None => {}
            PersistOp::Insert(fact) => {
                self.db
                    .insert_bitemporal_fact(&self.run_id, &fact, &self.embedding_model)
                    .await
                    .map_err(map_story_memory_error)?;
            }
            PersistOp::Supersede {
                old_id,
                new_fact,
                world_min,
            } => {
                self.db
                    .supersede_bitemporal_fact(
                        &self.run_id,
                        &old_id,
                        &new_fact,
                        world_min,
                        &self.embedding_model,
                    )
                    .await
                    .map_err(map_story_memory_error)?;
            }
            PersistOp::Resolve {
                fact_id,
                world_min,
                note,
            } => {
                self.db
                    .resolve_bitemporal_fact(
                        &self.run_id,
                        &fact_id,
                        world_min,
                        note.as_deref(),
                        &self.embedding_model,
                    )
                    .await
                    .map_err(map_story_memory_error)?;
            }
            PersistOp::Reveal {
                fact_id,
                updated,
                turn,
            } => {
                self.db
                    .reveal_bitemporal_secret(
                        &self.run_id,
                        &fact_id,
                        &updated,
                        turn,
                        &self.embedding_model,
                    )
                    .await
                    .map_err(map_story_memory_error)?;
            }
        }

        *graph = staged;
        Ok(created_id)
    }

    fn dossier_lookup_targets(query: &RetrievalQuery) -> (&'static [&'static str], Vec<String>) {
        let tiers: &'static [&'static str] = match query.audience {
            MemoryAudience::Dm | MemoryAudience::Party | MemoryAudience::Member(_) => {
                &["party", "public"]
            }
            MemoryAudience::Public | MemoryAudience::Npc(_) => &["public"],
        };
        let mut entity_ids: Vec<String> = query
            .present_entity_ids
            .iter()
            .chain(&query.focus_entity_ids)
            .map(|id| normalize_entity_id(id))
            .filter(|id| !id.is_empty())
            .collect();
        entity_ids.sort();
        entity_ids.dedup();
        (tiers, entity_ids)
    }
}

impl AsyncStoryMemoryStore for PostgresStoryMemoryAdapter {
    fn apply_delta_async(&self, delta: FactDelta) -> MemoryFuture<'_, Option<FactId>> {
        Box::pin(async move { self.apply_one_delta(delta).await })
    }

    fn apply_deltas_async(&self, deltas: Vec<FactDelta>) -> MemoryFuture<'_, Vec<FactId>> {
        Box::pin(async move {
            let mut created = Vec::new();
            for delta in deltas {
                if let Some(fact_id) = self.apply_one_delta(delta).await? {
                    created.push(fact_id);
                }
            }
            Ok(created)
        })
    }

    fn retrieve_context_async<'a>(
        &'a self,
        query: &'a RetrievalQuery,
        config: &'a MemoryEngineConfig,
    ) -> MemoryFuture<'a, ContextPack> {
        Box::pin(async move {
            let cfg = config.clone().sanitized();
            let pg_limit = cfg.max_prompt_facts.clamp(1, MAXIMUM_QUERY_EVENTS);
            let pg_facts = self
                .db
                .search_bitemporal_facts(&self.run_id, query, &self.embedding_model, pg_limit)
                .await
                .map_err(map_story_memory_error)?;

            let (tiers, entity_ids) = Self::dossier_lookup_targets(query);
            let missing_dossier_entities: Vec<String> = {
                let graph = self.graph.read().await;
                let missing: Vec<String> = entity_ids
                    .into_iter()
                    .filter(|entity_id| {
                        tiers
                            .iter()
                            .any(|tier| graph.dossier(entity_id, tier).is_none())
                    })
                    .collect();
                if missing.is_empty() && pg_facts.iter().all(|fact| graph.fact(&fact.id).is_some())
                {
                    return Ok(retrieve_context(&graph, query, &cfg));
                }
                missing
            };

            let mut fetched_dossiers = if missing_dossier_entities.is_empty() {
                Vec::new()
            } else {
                self.db
                    .dossiers_batch(&self.run_id, &missing_dossier_entities, tiers)
                    .await
                    .map_err(map_story_memory_error)?
            };

            let graph = self.graph.read().await;
            let missing_facts: Vec<CanonicalFact> = pg_facts
                .into_iter()
                .filter(|fact| graph.fact(&fact.id).is_none())
                .collect();
            fetched_dossiers.retain(|row| graph.dossier(&row.entity_id, &row.audience).is_none());

            if missing_facts.is_empty() && fetched_dossiers.is_empty() {
                return Ok(retrieve_context(&graph, query, &cfg));
            }

            let mut working_graph = graph.clone();
            drop(graph);

            for fact in missing_facts {
                // Best-effort hydration of remote rows; invalid or duplicate rows stay skipped.
                let _ = working_graph.assert_fact(NewFact {
                    id: Some(fact.id),
                    kind: fact.kind,
                    text: fact.text,
                    subject_id: fact.subject_id,
                    related_ids: fact.related_ids,
                    place_id: fact.place_id,
                    witness_ids: fact.witness_ids,
                    visibility: fact.visibility,
                    salience: fact.salience,
                    valid_from_world_min: fact.valid_from_world_min,
                    created_turn: fact.created_turn,
                    source_turn_seq: fact.source_turn_seq,
                    reveal_conditions: fact.reveal_conditions,
                    embedding: fact.embedding,
                });
            }
            for row in fetched_dossiers {
                working_graph.upsert_dossier(row_to_dossier(row));
            }
            Ok(retrieve_context(&working_graph, query, &cfg))
        })
    }

    fn active_facts_at_async(&self, world_min: u64) -> MemoryFuture<'_, Vec<CanonicalFact>> {
        Box::pin(async move {
            self.db
                .query_active_facts_at(&self.run_id, &MemoryAudience::Dm, world_min)
                .await
                .map_err(map_story_memory_error)
        })
    }

    fn entity_async<'a>(&'a self, id: &'a str) -> MemoryFuture<'a, Option<EntityCard>> {
        Box::pin(async move {
            let graph = self.graph.read().await;
            Ok(graph.entity(id).cloned())
        })
    }

    fn resolve_entity_id_async<'a>(
        &'a self,
        name_or_id: &'a str,
    ) -> MemoryFuture<'a, Option<EntityId>> {
        Box::pin(async move {
            let graph = self.graph.read().await;
            Ok(graph.resolve_entity_id(name_or_id).map(str::to_owned))
        })
    }

    fn entities_needing_dossier_async(&self, threshold: u32) -> MemoryFuture<'_, Vec<EntityId>> {
        Box::pin(async move {
            let graph = self.graph.read().await;
            Ok(graph.entities_needing_dossier(threshold))
        })
    }

    fn upsert_dossier_async(&self, dossier: EntityDossier) -> MemoryFuture<'_, ()> {
        Box::pin(async move {
            if let Some(row) = dossier_to_row(&dossier) {
                self.db
                    .put_dossier(&self.run_id, &row)
                    .await
                    .map_err(map_story_memory_error)?;
            }
            let mut graph = self.graph.write().await;
            graph.upsert_dossier(dossier);
            Ok(())
        })
    }

    fn rewind_to_turn_seq_async(&self, max_seq: u64) -> MemoryFuture<'_, ()> {
        Box::pin(async move {
            self.db
                .rewind_facts_to_turn_seq(&self.run_id, max_seq)
                .await
                .map_err(map_story_memory_error)?;
            let mut graph = self.graph.write().await;
            graph.rewind_to_turn_seq(max_seq);
            Ok(())
        })
    }

    fn snapshot_json_async(&self) -> MemoryFuture<'_, String> {
        Box::pin(async move {
            let graph = self.graph.read().await;
            graph.snapshot_json()
        })
    }

    fn restore_snapshot_json_async<'a>(&'a self, json: &'a str) -> MemoryFuture<'a, ()> {
        Box::pin(async move {
            let restored = InMemoryFactGraph::from_snapshot_json(json)?;
            let facts: Vec<CanonicalFact> = restored.facts().cloned().collect();
            for fact in &facts {
                self.db
                    .insert_bitemporal_fact(&self.run_id, fact, &self.embedding_model)
                    .await
                    .map_err(map_story_memory_error)?;
            }
            let mut graph = self.graph.write().await;
            *graph = restored;
            Ok(())
        })
    }
}
